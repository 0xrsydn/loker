use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use chrono::{DateTime, NaiveDate, Utc};
use loker_core::model::{Eligibility, Elsewhere, Method, NewJob, Pay, Workplace};
use loker_core::normalize::{self, decode_entities, eligibility_from_text, employment_type};
use loker_core::store::Store;
use reqwest::Url;
use serde_json::{Map, Value};

use crate::{HttpClient, get_text, html_to_md};

pub const VERIFY_DETAILS: usize = 20;
const MAX_DETAIL_PAGES: usize = 500;
const ID_FIELD: &str = "_id";
const PAGE_URL_FIELD: &str = "_page_url";
const INCOMPLETE_FIELD: &str = "_incomplete";

const ASSET_EXTENSIONS: &[&str] = &[
    ".css", ".js", ".mjs", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico", ".pdf",
    ".woff", ".woff2", ".ttf", ".eot", ".xml", ".json", ".txt", ".zip", ".tar", ".gz", ".mp4",
    ".webm", ".mp3", ".wav",
];

pub fn parse_target(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(char::is_whitespace) {
        return None;
    }
    let without_scheme = if let Some((scheme, rest)) = raw.split_once("://") {
        if !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        rest
    } else {
        raw
    };
    let parsed = Url::parse(&format!("https://{without_scheme}")).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host.parse::<IpAddr>().is_ok() || host.starts_with('[') || !valid_host(&host) {
        return None;
    }
    let path = normalize_path(parsed.path());
    Some((host, path))
}

fn valid_host(host: &str) -> bool {
    if !host.contains('.')
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    }
}

pub fn canonical_id(host: &str, path: &str) -> String {
    if path == "/" {
        format!("jsonld:{host}")
    } else {
        format!("jsonld:{host}{path}")
    }
}

pub fn complete_id(raw: &Value) -> Option<String> {
    if raw.get(INCOMPLETE_FIELD).and_then(Value::as_bool) == Some(true) {
        return None;
    }
    raw.get(ID_FIELD).and_then(crate::as_string)
}

pub async fn fetch(
    client: &HttpClient,
    host: &str,
    path: &str,
    source_id: &str,
    store: Option<&Store>,
) -> anyhow::Result<Vec<Value>> {
    let index_url = crate::host_url(host, path);
    let index_html = get_text(client, &index_url).await?;

    let inline = extract_job_postings(&index_html);
    if !inline.is_empty() {
        return Ok(tag_inline(inline, host, path));
    }

    let mut detail_paths = extract_detail_paths(&index_html, host, path);
    if detail_paths.is_empty()
        && let Ok(sitemap) = get_text(client, &crate::host_url(host, "/sitemap.xml")).await
    {
        detail_paths = extract_sitemap_paths(&sitemap, host, path);
    }
    if store.is_none() {
        detail_paths.truncate(VERIFY_DETAILS);
    } else {
        detail_paths.truncate(MAX_DETAIL_PAGES);
    }
    if detail_paths.is_empty() {
        return Ok(Vec::new());
    }

    let mut stored: HashMap<String, Value> = match store {
        Some(store) => store.live_raw_ids(source_id, &detail_paths).await?,
        None => HashMap::new(),
    };

    let targets: Vec<(usize, String)> = detail_paths.iter().cloned().enumerate().collect();
    let total = targets.len();
    let host_owned = host.to_string();
    let mut tasks = crate::Paced::start(
        targets,
        move |_| host_owned.clone(),
        |(i, detail_path)| {
            let client = client.clone();
            let url = crate::host_url(host, &detail_path);
            async move { (i, detail_path, url.clone(), get_text(&client, &url).await) }
        },
    );

    let mut fetched: Vec<Option<Vec<Value>>> = vec![None; total];
    let mut failed = 0usize;
    let mut unrecovered_error = false;
    let mut last_error: Option<anyhow::Error> = None;

    while let Some((_, done)) = tasks.next().await {
        let (i, detail_path, url, res) = done?;
        match res {
            Ok(html) => {
                let postings = extract_job_postings(&html);
                if !postings.is_empty() {
                    fetched[i] = Some(tag_detail(postings, host, &detail_path));
                }
            }
            Err(e) if is_gone(&e) => {}
            Err(e) => {
                tracing::warn!(%url, "jsonld: skipping detail page: {e:#}");
                failed += 1;
                last_error = Some(e);
                if let Some(prev) = stored.remove(&detail_path) {
                    fetched[i] = Some(vec![prev]);
                } else {
                    unrecovered_error = true;
                }
            }
        }
    }

    if total > 0 && failed == total && fetched.iter().all(Option::is_none) {
        return Err(
            last_error.unwrap_or_else(|| anyhow::anyhow!("jsonld: all detail requests failed"))
        );
    }

    let mut out: Vec<Value> = fetched.into_iter().flatten().flatten().collect();
    if unrecovered_error {
        for item in &mut out {
            if let Some(obj) = item.as_object_mut() {
                obj.insert(INCOMPLETE_FIELD.into(), Value::Bool(true));
            }
        }
    }
    Ok(out)
}

fn is_gone(e: &anyhow::Error) -> bool {
    matches!(
        e.downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status),
        Some(reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::GONE)
    )
}

fn tag_inline(postings: Vec<Value>, host: &str, base_path: &str) -> Vec<Value> {
    let page_url = format!("https://{host}{base_path}");
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(postings.len());
    for (idx, mut posting) in postings.into_iter().enumerate() {
        let Some(obj) = posting.as_object_mut() else {
            continue;
        };
        let mut id = posting_id(obj).unwrap_or_else(|| format!("{base_path}#{idx}"));
        if !seen.insert(id.clone()) {
            id = format!("{id}#{idx}");
            seen.insert(id.clone());
        }
        obj.insert(ID_FIELD.into(), Value::String(id));
        obj.insert(PAGE_URL_FIELD.into(), Value::String(page_url.clone()));
        out.push(posting);
    }
    out
}

fn tag_detail(postings: Vec<Value>, host: &str, detail_path: &str) -> Vec<Value> {
    let page_url = format!("https://{host}{detail_path}");
    let multiple = postings.len() > 1;
    let mut out = Vec::with_capacity(postings.len());
    for (idx, mut posting) in postings.into_iter().enumerate() {
        let Some(obj) = posting.as_object_mut() else {
            continue;
        };
        let id = if multiple {
            posting_id(obj).unwrap_or_else(|| format!("{detail_path}#{idx}"))
        } else {
            detail_path.to_string()
        };
        obj.insert(ID_FIELD.into(), Value::String(id));
        obj.insert(PAGE_URL_FIELD.into(), Value::String(page_url.clone()));
        out.push(posting);
    }
    out
}

fn posting_id(obj: &Map<String, Value>) -> Option<String> {
    if let Some(id) = obj.get("identifier").and_then(identifier_value) {
        return Some(id);
    }
    if let Some(raw_url) = obj.get("url").and_then(Value::as_str)
        && let Ok(parsed) = Url::parse(raw_url.trim())
    {
        let p = normalize_path(parsed.path());
        if p != "/" {
            return Some(p);
        }
    }
    None
}

fn identifier_value(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(map) => map
            .get("value")
            .and_then(crate::as_string)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

pub fn extract_job_postings(html: &str) -> Vec<Value> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<script") {
        let start = pos + rel;
        let Some(open_end_rel) = html[start..].find('>') else {
            break;
        };
        let open_end = start + open_end_rel;
        let open_tag = &lower[start..=open_end];
        let body_start = open_end + 1;
        let Some(close_rel) = lower[body_start..].find("</script") else {
            break;
        };
        let body_end = body_start + close_rel;
        pos = body_end + 9;
        if !is_ld_json_tag(open_tag) {
            continue;
        }
        let body = html[body_start..body_end]
            .trim()
            .trim_start_matches("<!--")
            .trim_end_matches("-->")
            .trim();
        if body.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(body) {
            collect_job_postings(&value, &mut out);
        }
    }
    out
}

fn is_ld_json_tag(open_tag_lower: &str) -> bool {
    open_tag_lower.contains("application/ld+json")
}

fn collect_job_postings(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_job_postings(item, out);
            }
        }
        Value::Object(map) => {
            if map.get("@type").is_some_and(is_job_posting_type) {
                out.push(value.clone());
                return;
            }
            if let Some(graph) = map.get("@graph") {
                collect_job_postings(graph, out);
            }
        }
        _ => {}
    }
}

fn is_job_posting_type(v: &Value) -> bool {
    match v {
        Value::String(s) => {
            let t = s.trim();
            t.eq_ignore_ascii_case("JobPosting")
                || t.ends_with("/JobPosting")
                || t.ends_with(":JobPosting")
        }
        Value::Array(items) => items.iter().any(is_job_posting_type),
        _ => false,
    }
}

pub fn extract_detail_paths(html: &str, host: &str, base_path: &str) -> Vec<String> {
    let base_for_join = if base_path == "/" {
        format!("https://{host}/")
    } else {
        format!("https://{host}{base_path}/")
    };
    let Ok(base_url) = Url::parse(&base_for_join) else {
        return Vec::new();
    };
    let lower = html.to_ascii_lowercase();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<a") {
        let start = pos + rel;
        let next_char = lower.as_bytes().get(start + 2).copied();
        if !matches!(next_char, Some(b' ' | b'\t' | b'\n' | b'\r' | b'>')) {
            pos = start + 2;
            continue;
        }
        let Some(end_rel) = html[start..].find('>') else {
            break;
        };
        let end = start + end_rel;
        pos = end + 1;
        if let Some(href) = attr_value(&html[start..=end], "href") {
            let href = decode_entities(href.trim());
            if let Some(candidate) = resolve_detail_path(&base_url, &href, host, base_path)
                && seen.insert(candidate.clone())
            {
                out.push(candidate);
            }
        }
    }
    out
}

pub fn extract_sitemap_paths(xml: &str, host: &str, base_path: &str) -> Vec<String> {
    let Ok(base_url) = Url::parse(&format!("https://{host}/")) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find("<loc>") {
        let start = pos + rel + 5;
        let Some(end_rel) = xml[start..].find("</loc>") else {
            break;
        };
        let raw = decode_entities(xml[start..start + end_rel].trim());
        pos = start + end_rel + 6;
        if let Some(candidate) = resolve_detail_path(&base_url, &raw, host, base_path)
            && seen.insert(candidate.clone())
        {
            out.push(candidate);
        }
    }
    out
}

fn resolve_detail_path(base: &Url, href: &str, host: &str, base_path: &str) -> Option<String> {
    if href.is_empty()
        || href.starts_with('#')
        || href.starts_with("mailto:")
        || href.starts_with("tel:")
        || href.starts_with("javascript:")
    {
        return None;
    }
    let resolved = base.join(href).ok()?;
    if resolved.scheme() != "https" || resolved.query().is_some() {
        return None;
    }
    if !resolved
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case(host))
    {
        return None;
    }
    let path = normalize_path(resolved.path());
    if path == base_path {
        return None;
    }
    if base_path != "/" {
        let prefix = format!("{base_path}/");
        if !path.starts_with(&prefix) {
            return None;
        }
    }
    let lower_path = path.to_ascii_lowercase();
    if ASSET_EXTENSIONS.iter().any(|ext| lower_path.ends_with(ext)) {
        return None;
    }
    Some(path)
}

fn attr_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(name) {
        let start = pos + rel;
        let before = start
            .checked_sub(1)
            .and_then(|i| lower.as_bytes().get(i).copied());
        let after = start + name.len();
        pos = after;
        if !matches!(before, Some(b' ' | b'\t' | b'\n' | b'\r')) {
            continue;
        }
        let rest = tag[after..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        if let Some(q) = rest.bytes().next().filter(|b| *b == b'"' || *b == b'\'') {
            let inner = &rest[1..];
            let end = inner.find(q as char)?;
            return Some(&inner[..end]);
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        return Some(&rest[..end]);
    }
    None
}

pub fn transform(source_id: &str, host: &str, raw: Value) -> anyhow::Result<NewJob> {
    let obj = raw
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("jsonld: expected a JobPosting object"))?;
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("jsonld: missing `title`"))?
        .to_string();
    let source_job_id = obj
        .get(ID_FIELD)
        .and_then(crate::as_string)
        .or_else(|| posting_id(obj))
        .ok_or_else(|| anyhow::anyhow!("jsonld: missing job id"))?;
    let page_url = obj
        .get(PAGE_URL_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("http"));
    let job_url = obj
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("http"));
    let canonical_url = job_url
        .or(page_url)
        .map(String::from)
        .unwrap_or_else(|| format!("https://{host}{source_job_id}"));
    let source_url = page_url
        .map(String::from)
        .unwrap_or_else(|| canonical_url.clone());

    let (company, company_logo) = extract_org(obj.get("hiringOrganization"), host);
    let description_md = html_to_md(obj.get("description").and_then(Value::as_str))?;
    let desc_text = description_md.as_deref().unwrap_or("");
    let employment_type = first_string(obj.get("employmentType")).map(|s| employment_type(&s));
    let category = crate::categories(
        string_list(obj.get("occupationalCategory"))
            .into_iter()
            .chain(string_list(obj.get("industry"))),
    );
    let posted_at = obj
        .get("datePosted")
        .and_then(Value::as_str)
        .and_then(parse_date);
    let expires_at = obj
        .get("validThrough")
        .and_then(Value::as_str)
        .and_then(parse_date);
    let pay = obj.get("baseSalary").and_then(parse_salary);
    let eligibility = extract_eligibility(obj, desc_text);

    Ok(NewJob {
        source_id: source_id.into(),
        source_job_id,
        source_url,
        canonical_url,
        apply_url: None,
        title,
        company,
        company_logo,
        seniority: None,
        employment_type,
        category,
        eligibility,
        pay,
        tech_tags: Vec::new(),
        description_md,
        posted_at,
        expires_at,
        visa: None,
        experience: None,
        raw,
    })
}

fn extract_org(org: Option<&Value>, host: &str) -> (String, Option<String>) {
    let fallback = host.strip_prefix("www.").unwrap_or(host).to_string();
    match org {
        Some(Value::String(s)) if !s.trim().is_empty() => (s.trim().to_string(), None),
        Some(Value::Object(map)) => {
            let name = map
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or(fallback);
            let logo = match map.get("logo") {
                Some(Value::String(s)) => Some(s.trim().to_string()),
                Some(Value::Object(l)) => l
                    .get("url")
                    .or_else(|| l.get("contentUrl"))
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string()),
                _ => None,
            }
            .filter(|s| !s.is_empty());
            (name, logo)
        }
        _ => (fallback, None),
    }
}

fn first_string(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Array(items) => items.iter().find_map(|i| first_string(Some(i))),
        _ => None,
    }
}

fn string_list(v: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => out.push(s.trim().to_string()),
        Some(Value::Object(map)) => {
            if let Some(s) = map
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(s.to_string());
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                out.extend(string_list(Some(item)));
            }
        }
        _ => {}
    }
    out
}

fn parse_date(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
        .or_else(|| {
            NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .map(|dt| dt.and_utc())
        })
}

fn parse_salary(v: &Value) -> Option<Pay> {
    let obj = v.as_object()?;
    let currency = obj
        .get("currency")
        .or_else(|| obj.get("priceCurrency"))
        .and_then(Value::as_str)?;
    let value = obj.get("value")?;
    match value {
        Value::Object(q) => {
            let min = q.get("minValue").and_then(as_f64);
            let max = q.get("maxValue").and_then(as_f64);
            let single = q.get("value").and_then(as_f64);
            let (min, max) = if min.is_some() || max.is_some() {
                (min, max)
            } else {
                (single, single)
            };
            let unit = q
                .get("unitText")
                .and_then(Value::as_str)
                .or_else(|| obj.get("unitText").and_then(Value::as_str))?;
            normalize::pay(min, max, Some(currency), Some(unit))
        }
        other => {
            let amount = as_f64(other)?;
            let unit = obj.get("unitText").and_then(Value::as_str)?;
            normalize::pay(Some(amount), Some(amount), Some(currency), Some(unit))
        }
    }
}

fn as_f64(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| {
        v.as_str()
            .and_then(|s| s.trim().replace(',', "").parse().ok())
    })
}

fn is_telecommute(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("telecommute"),
        Some(Value::Array(items)) => items.iter().any(|i| is_telecommute(Some(i))),
        _ => false,
    }
}

fn extract_applicant_locations(v: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => out.push(s.trim().to_string()),
        Some(Value::Object(map)) => {
            if let Some(name) = map
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(name.to_string());
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                out.extend(extract_applicant_locations(Some(item)));
            }
        }
        _ => {}
    }
    out
}

fn extract_job_locations(v: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => out.push(s.trim().to_string()),
        Some(Value::Object(map)) => {
            if let Some(addr) = map.get("address") {
                match addr {
                    Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_string()),
                    Value::Object(a) => {
                        let mut parts = Vec::new();
                        for key in ["addressLocality", "addressRegion"] {
                            if let Some(s) = a
                                .get(key)
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                parts.push(s.to_string());
                            }
                        }
                        if let Some(c) = a.get("addressCountry") {
                            let country = match c {
                                Value::String(s) => Some(s.trim().to_string()),
                                Value::Object(cm) => cm
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .map(|s| s.trim().to_string()),
                                _ => None,
                            };
                            if let Some(c) = country.filter(|s| !s.is_empty()) {
                                parts.push(c);
                            }
                        }
                        if !parts.is_empty() {
                            out.push(parts.join(", "));
                            return out;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(name) = map
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(name.to_string());
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                out.extend(extract_job_locations(Some(item)));
            }
        }
        _ => {}
    }
    out
}

fn leading_remote_place(description_md: &str) -> Option<String> {
    let first_line = description_md
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?;
    if first_line.chars().count() > 100 {
        return None;
    }
    let lower = first_line.to_ascii_lowercase();
    let rest = if lower.starts_with("fully remote") {
        &first_line[12..]
    } else if lower.starts_with("remote") {
        &first_line[6..]
    } else {
        return None;
    };
    let rest = rest.trim_start();
    let rest = rest
        .strip_prefix('·')
        .or_else(|| rest.strip_prefix('•'))
        .or_else(|| rest.strip_prefix('—'))
        .or_else(|| rest.strip_prefix('–'))
        .or_else(|| rest.strip_prefix('-'))
        .or_else(|| rest.strip_prefix('|'))
        .or_else(|| rest.strip_prefix(':'))?
        .trim();
    if rest.is_empty() {
        return None;
    }
    let cleaned = strip_timezone_parens(rest);
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

fn strip_timezone_parens(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(')') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inside = &after[..close];
        let lower = inside.to_ascii_lowercase();
        if !(lower.contains("time zone") || lower.contains("timezone") || lower.contains("hours")) {
            out.push('(');
            out.push_str(inside);
            out.push(')');
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

fn first_locality(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Object(map) => map
            .get("address")
            .and_then(|a| a.get("addressLocality"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from),
        Value::Array(items) => items.iter().find_map(|i| first_locality(Some(i))),
        _ => None,
    }
}

fn extract_eligibility(obj: &Map<String, Value>, description_md: &str) -> Eligibility {
    let telecommute = is_telecommute(obj.get("jobLocationType"));
    let applicant_locs = extract_applicant_locations(obj.get("applicantLocationRequirements"));
    let job_locs = extract_job_locations(obj.get("jobLocation"));

    if telecommute {
        if !applicant_locs.is_empty() {
            return eligibility_from_text(&applicant_locs.join("; "), Some(true));
        }
        if !job_locs.is_empty() {
            return crate::remote_listed("JSON-LD", &job_locs.join("; "), description_md, true);
        }
        if let Some(place) = leading_remote_place(description_md) {
            let parsed = eligibility_from_text(&place, Some(true));
            if parsed.names_places() || parsed.elsewhere == Elsewhere::Open {
                return parsed;
            }
        }
        return Eligibility {
            workplace: Workplace::Remote,
            elsewhere: Elsewhere::NotStated,
            confidence: 0.4,
            evidence: Some("JSON-LD: TELECOMMUTE, no location stated".into()),
            ..Eligibility::unknown(Method::Rules)
        };
    }

    if !job_locs.is_empty() {
        let text = job_locs.join("; ");
        let lower = text.to_ascii_lowercase();
        let hinted = lower.contains("remote") || lower.contains("hybrid");
        let mut e = eligibility_from_text(&text, (!hinted).then_some(false));
        if matches!(e.workplace, Workplace::Onsite | Workplace::Hybrid)
            && let Some(city) = first_locality(obj.get("jobLocation"))
        {
            e.onsite_city = Some(city);
        }
        return e;
    }

    Eligibility::unknown(Method::Rules)
}
