use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use chrono::{DateTime, NaiveDate, Utc};
use loker_core::model::{
    Eligibility, Elsewhere, Experience, ExperienceMethod, Method, NewJob, Pay, Workplace,
};
use loker_core::normalize;
use loker_core::store::Store;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{HttpClient, Paced, as_f64};

pub const SOURCE_ID: &str = "glints";
const MAX_PAGES: u32 = 50;
const BASE: &str = "https://glints.com";
const GRAPHQL_PATH: &str = "/api/v2-alc/graphql?op=searchJobsV3";
const DETAIL_PATH: &str = "/api/v2/job/";
const SITEMAP_INDEX_PATH: &str = "/sitemap_index.xml";
const PAGE_SIZE: u32 = 50;
const DETAIL_CHUNK: usize = 500;
const VERIFY_DETAILS: usize = 20;
const TYPES: [&str; 5] = [
    "FULL_TIME",
    "CONTRACT",
    "PART_TIME",
    "INTERNSHIP",
    "PROJECT_BASED",
];
const ARRANGEMENTS: [&str; 3] = ["ONSITE", "HYBRID", "REMOTE"];

pub async fn fetch(
    client: &HttpClient,
    pages: u32,
    store: Option<&Store>,
) -> anyhow::Result<Vec<Value>> {
    let pages = pages.clamp(1, MAX_PAGES) as usize;
    let device = device_id();
    let index_url = crate::url(BASE, SITEMAP_INDEX_PATH);
    let index = ask_text(&index_url, || sitemap_request(client, &index_url, &device))
        .await?
        .ok_or_else(|| anyhow::anyhow!("glints sitemap index: not found"))?;
    let mut maps = native_sitemaps(&index);
    maps.sort_by_key(|(number, _)| *number);
    maps.dedup_by_key(|(number, _)| *number);
    maps.truncate(pages);
    if maps.is_empty() {
        anyhow::bail!("glints sitemap index: no sitemap_job_id files");
    }
    let sitemap_ids = sitemap_jobs(client, &device, maps).await?;

    let recent = recent(client, &device).await?;
    if recent.is_empty() {
        anyhow::bail!("glints recent search: returned no jobs");
    }
    let mut stored: HashMap<String, Value> = match store {
        Some(store) => {
            let mut lookup: Vec<String> = recent
                .iter()
                .map(|(id, _)| id.clone())
                .chain(sitemap_ids.iter().cloned())
                .collect();
            lookup.sort_unstable();
            lookup.dedup();
            store.live_raw_ids(SOURCE_ID, &lookup).await?
        }
        None => HashMap::new(),
    };
    let mut wanted: Vec<String> = Vec::new();
    let mut reused: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if store.is_some() {
        for (id, updated_at) in recent {
            if !seen.insert(id.clone()) {
                continue;
            }
            if stored
                .get(&id)
                .is_some_and(|kept| !needs_detail(Some(kept), updated_at.as_deref()))
            {
                if let Some(kept) = stored.remove(&id) {
                    reused.push(kept);
                }
            } else {
                wanted.push(id);
            }
        }
    }
    for id in sitemap_ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        match stored.remove(&id) {
            Some(kept) => reused.push(kept),
            None => wanted.push(id),
        }
    }
    drop(stored);
    if store.is_none() {
        wanted.truncate(VERIFY_DETAILS);
    }

    let mut out = reused;
    for chunk in wanted.chunks(DETAIL_CHUNK) {
        out.extend(details(client, &device, chunk.to_vec()).await?);
    }
    Ok(out)
}

fn sitemap_request(client: &HttpClient, url: &str, device: &str) -> reqwest::RequestBuilder {
    client
        .get(url)
        .header("accept", "application/xml,text/xml,*/*;q=0.8")
        .header("accept-language", "id")
        .header("x-glints-country-code", "ID")
        .header("cookie", format!("deviceid={device}"))
}

fn locs(xml: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<loc>") {
        rest = &rest[start + "<loc>".len()..];
        let Some(end) = rest.find("</loc>") else {
            break;
        };
        let loc = rest[..end].trim();
        if !loc.is_empty() {
            out.push(loc);
        }
        rest = &rest[end + "</loc>".len()..];
    }
    out
}

fn native_sitemaps(index: &str) -> Vec<(u32, String)> {
    locs(index)
        .into_iter()
        .filter_map(|loc| {
            let path = reqwest::Url::parse(loc).ok()?.path().to_string();
            let file = path.rsplit('/').next()?;
            let number = file
                .strip_prefix("sitemap_job_id_")?
                .strip_suffix(".xml")?
                .parse::<u32>()
                .ok()?;
            Some((number, path))
        })
        .collect()
}

fn is_uuid(value: &str) -> bool {
    value.len() == 36
        && value.chars().enumerate().all(|(index, ch)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                ch == '-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
}

fn job_id_from_loc(loc: &str) -> Option<&str> {
    let path = loc
        .split(['?', '#'])
        .next()
        .unwrap_or(loc)
        .trim_end_matches('/');
    path.rsplit('/').next().filter(|id| is_uuid(id))
}

async fn sitemap_jobs(
    client: &HttpClient,
    device: &str,
    maps: Vec<(u32, String)>,
) -> anyhow::Result<Vec<String>> {
    let targets: Vec<(usize, String)> = maps
        .into_iter()
        .enumerate()
        .map(|(index, (_, path))| (index, crate::url(BASE, &path)))
        .collect();
    let mut fetched: Vec<Option<String>> = vec![None; targets.len()];
    let mut tasks = Paced::start(
        targets,
        |_| "glints.com",
        |(index, url)| {
            let client = client.clone();
            let device = device.to_string();
            async move {
                let text = ask_text(&url, || sitemap_request(&client, &url, &device)).await;
                (index, text)
            }
        },
    );
    while let Some((_, done)) = tasks.next().await {
        let (index, text) = done?;
        fetched[index] = text?;
    }
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for xml in fetched.into_iter().flatten() {
        for loc in locs(&xml) {
            let Some(id) = job_id_from_loc(loc) else {
                continue;
            };
            if seen.insert(id.to_string()) {
                ids.push(id.to_string());
            }
        }
    }
    Ok(ids)
}

fn needs_detail(stored: Option<&Value>, updated_at: Option<&str>) -> bool {
    match stored {
        Some(raw) => raw.get("updatedAt").and_then(Value::as_str) != updated_at,
        None => true,
    }
}

fn recent_body() -> Value {
    let mut definitions = Vec::new();
    let mut fields = Vec::new();
    let mut variables = Map::new();
    let mut index = 0;
    for kind in TYPES {
        for arrangement in ARRANGEMENTS {
            let name = format!("b{index}");
            definitions.push(format!("${name}: JobSearchConditionInput!"));
            fields.push(format!(
                "{name}: searchJobsV3(data: ${name}) {{ jobsInPage {{ id updatedAt }} }}"
            ));
            variables.insert(
                name,
                json!({
                    "CountryCode": "ID",
                    "includeExternalJobs": false,
                    "pageSize": PAGE_SIZE,
                    "page": 1,
                    "sortBy": "LATEST",
                    "type": [kind],
                    "workArrangementOptions": [arrangement]
                }),
            );
            index += 1;
        }
    }
    json!({
        "query": format!(
            "query searchJobsV3({}) {{ {} }}",
            definitions.join(", "),
            fields.join(" ")
        ),
        "operationName": "searchJobsV3",
        "variables": variables
    })
}

async fn recent(
    client: &HttpClient,
    device: &str,
) -> anyhow::Result<Vec<(String, Option<String>)>> {
    let url = crate::url(BASE, GRAPHQL_PATH);
    let body = recent_body();
    let value = ask_json(&url, || {
        client
            .post(&url)
            .header("accept-language", "id")
            .header("x-glints-country-code", "ID")
            .header("cookie", format!("deviceid={device}"))
            .json(&body)
    })
    .await?
    .ok_or_else(|| anyhow::anyhow!("glints recent search: not found"))?;
    if let Some(errors) = value
        .get("errors")
        .filter(|errors| !errors.is_null() && !errors.as_array().is_some_and(Vec::is_empty))
    {
        anyhow::bail!("glints recent search: {errors}");
    }
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("glints recent search: expected a data object"))?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for result in data.values() {
        let Some(listed) = result.get("jobsInPage").and_then(Value::as_array) else {
            continue;
        };
        for job in listed {
            let Some(id) = job
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            if seen.insert(id.to_string()) {
                out.push((
                    id.to_string(),
                    job.get("updatedAt")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                ));
            }
        }
    }
    Ok(out)
}

async fn details(
    client: &HttpClient,
    device: &str,
    ids: Vec<String>,
) -> anyhow::Result<Vec<Value>> {
    let targets: Vec<(usize, String, String)> = ids
        .into_iter()
        .enumerate()
        .map(|(index, id)| {
            let url = crate::url(BASE, &format!("{DETAIL_PATH}{}", crate::segment(&id)));
            (index, id, url)
        })
        .collect();
    let mut fetched: Vec<Option<Value>> = vec![None; targets.len()];
    let mut tasks = Paced::start(
        targets,
        |_| "glints.com",
        |(index, id, url)| {
            let client = client.clone();
            let device = device.to_string();
            async move {
                let detail = ask_json(&url, || {
                    client
                        .get(&url)
                        .header("accept-language", "id")
                        .header("x-glints-country-code", "ID")
                        .header("cookie", format!("deviceid={device}"))
                })
                .await;
                (index, id, detail)
            }
        },
    );
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut first_err: Option<anyhow::Error> = None;
    while let Some((_, done)) = tasks.next().await {
        let (index, id, detail) = done?;
        match detail {
            Ok(value) => {
                succeeded += 1;
                fetched[index] = value;
            }
            Err(err) => {
                tracing::warn!(%id, "skipping glints detail: {err:#}");
                failed += 1;
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if succeeded == 0 && failed > 0 {
        return Err(first_err.expect("recorded first detail error"));
    }
    let mut out = Vec::new();
    for detail in fetched.into_iter().flatten() {
        let Some(data) = detail.get("data").filter(|data| data.is_object()) else {
            continue;
        };
        let status = data.get("status").and_then(Value::as_str).unwrap_or("");
        let company_status = data
            .pointer("/company/status")
            .and_then(Value::as_str)
            .unwrap_or("");
        if status != "OPEN" || matches!(company_status, "BLOCKED" | "DELETED") {
            continue;
        }
        if let Some(job) = compact(data) {
            out.push(job);
        }
    }
    Ok(out)
}

async fn ask_text(
    url: &str,
    build: impl Fn() -> reqwest::RequestBuilder,
) -> anyhow::Result<Option<String>> {
    const ATTEMPTS: u32 = 3;
    let host = "glints.com";
    let mut attempt = 1;
    loop {
        crate::wait_out_cooldown(host).await;
        let sent = build().send().await;
        let backoff = Duration::from_secs(2u64.pow(attempt));
        let retry = match sent {
            Ok(response) if response.status().is_success() => match response.text().await {
                Ok(text) => return Ok(Some(text)),
                Err(e) if crate::transient(&e) => e.to_string(),
                Err(e) => return Err(e).with_context(|| format!("reading {url}")),
            },
            Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => {
                return Ok(None);
            }
            Ok(response) if crate::slowed_down(response.status()) => {
                let wait = crate::retry_after(response.headers())
                    .unwrap_or(backoff)
                    .min(crate::MAX_COOLDOWN);
                if attempt < ATTEMPTS {
                    tracing::warn!(%url, attempt, "the host asked us to slow down; pausing it for {wait:?}");
                    crate::cool_down(host, wait);
                    attempt += 1;
                    continue;
                }
                format!("HTTP {}", response.status())
            }
            Ok(response) if response.status().is_server_error() => {
                format!("HTTP {}", response.status())
            }
            Ok(response) => {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                anyhow::bail!(
                    "HTTP {status}: {}",
                    text.chars().take(200).collect::<String>()
                );
            }
            Err(e) if crate::transient(&e) => e.to_string(),
            Err(e) => return Err(e.into()),
        };
        if attempt == ATTEMPTS {
            anyhow::bail!("{url}: {retry} after {attempt} attempts");
        }
        tokio::time::sleep(backoff).await;
        attempt += 1;
    }
}

async fn ask_json(
    url: &str,
    build: impl Fn() -> reqwest::RequestBuilder,
) -> anyhow::Result<Option<Value>> {
    let Some(text) = ask_text(url, build).await? else {
        return Ok(None);
    };
    Ok(Some(
        serde_json::from_str(&text).with_context(|| format!("{url}: not JSON"))?,
    ))
}

fn compact(data: &Value) -> Option<Value> {
    let id = data.get("id").and_then(Value::as_str)?.trim();
    if id.is_empty() {
        return None;
    }
    let mut out = Map::new();
    for key in [
        "id",
        "title",
        "status",
        "type",
        "workArrangementOption",
        "createdAt",
        "updatedAt",
        "expiryDate",
        "shouldShowSalary",
        "descriptionJsonString",
        "minYearsOfExperience",
        "maxYearsOfExperience",
        "jobSource",
        "source",
        "externalApplyURL",
        "isRemote",
        "acceptsForeignApplications",
        "country",
        "location",
        "salaries",
        "skills",
        "hierarchicalJobCategory",
    ] {
        if let Some(value) = data.get(key).filter(|value| !value.is_null()) {
            out.insert(key.to_string(), value.clone());
        }
    }
    if let Some(company) = data.get("company") {
        let mut trimmed = Map::new();
        for key in ["id", "name", "brandName", "logo", "status", "industry"] {
            if let Some(value) = company.get(key).filter(|value| !value.is_null()) {
                trimmed.insert(key.to_string(), value.clone());
            }
        }
        out.insert("company".to_string(), Value::Object(trimmed));
    }
    Some(Value::Object(out))
}

static DEVICES: AtomicU64 = AtomicU64::new(1);

fn device_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = u128::from(DEVICES.fetch_add(1, Ordering::Relaxed));
    let mixed = nanos ^ (seq << 64) ^ (u128::from(std::process::id()) << 32);
    format!(
        "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
        (mixed >> 96) as u32,
        (mixed >> 80) as u16,
        ((mixed >> 64) as u16) & 0x0fff,
        ((mixed >> 48) as u16) & 0x0fff,
        (mixed & 0x0000_ffff_ffff_ffff) as u64
    )
}

#[derive(Deserialize)]
struct Country {
    code: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    name: Option<String>,
    formatted_name: Option<String>,
    level: Option<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    name: Option<String>,
    formatted_name: Option<String>,
    level: Option<u8>,
    country_code: Option<String>,
    parents: Option<Vec<Place>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Salary {
    min_amount: Option<Value>,
    max_amount: Option<Value>,
    salary_mode: Option<String>,
    salary_type: Option<String>,
    #[serde(rename = "CurrencyCode")]
    currency: Option<String>,
}

#[derive(Deserialize)]
struct Skill {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillEntry {
    skill: Option<Skill>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Company {
    name: Option<String>,
    brand_name: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
    level: Option<u8>,
}

#[derive(Deserialize)]
struct Category {
    name: Option<String>,
    parents: Option<Vec<Named>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    title: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    work_arrangement_option: Option<String>,
    is_remote: Option<bool>,
    accepts_foreign_applications: Option<bool>,
    should_show_salary: Option<bool>,
    salaries: Option<Vec<Salary>>,
    description_json_string: Option<String>,
    created_at: Option<String>,
    expiry_date: Option<String>,
    min_years_of_experience: Option<Value>,
    max_years_of_experience: Option<Value>,
    country: Option<Country>,
    location: Option<Location>,
    skills: Option<Vec<SkillEntry>>,
    company: Company,
    hierarchical_job_category: Option<Category>,
    #[serde(rename = "externalApplyURL")]
    external_apply_url: Option<String>,
    job_source: Option<String>,
}

fn clean(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn workplace(item: &Item) -> (Workplace, String) {
    let label = clean(item.work_arrangement_option.as_deref())
        .unwrap_or("missing")
        .to_string();
    let workplace = match label.to_ascii_uppercase().as_str() {
        "REMOTE" => Workplace::Remote,
        "HYBRID" => Workplace::Hybrid,
        "ONSITE" => Workplace::Onsite,
        _ if item.is_remote == Some(true) => Workplace::Remote,
        _ => Workplace::Unknown,
    };
    (workplace, label)
}

fn place_name<'a>(name: Option<&'a str>, formatted: Option<&'a str>) -> Option<&'a str> {
    clean(name).or_else(|| clean(formatted))
}

fn city(item: &Item) -> Option<&str> {
    let location = item.location.as_ref()?;
    for target in [3u8, 2u8] {
        if location.level == Some(target)
            && let Some(name) =
                place_name(location.name.as_deref(), location.formatted_name.as_deref())
        {
            return Some(name);
        }
        if let Some(found) = location
            .parents
            .as_ref()
            .into_iter()
            .flatten()
            .find(|parent| parent.level == Some(target))
            .and_then(|parent| place_name(parent.name.as_deref(), parent.formatted_name.as_deref()))
        {
            return Some(found);
        }
    }
    None
}

fn country_code(item: &Item) -> String {
    clean(
        item.country
            .as_ref()
            .and_then(|country| country.code.as_deref()),
    )
    .or_else(|| {
        clean(
            item.location
                .as_ref()
                .and_then(|l| l.country_code.as_deref()),
        )
    })
    .and_then(crate::alpha2)
    .unwrap_or_else(|| "ID".to_string())
}

fn location_label(item: &Item) -> Option<String> {
    let district = item.location.as_ref().and_then(|location| {
        clean(location.name.as_deref()).or_else(|| clean(location.formatted_name.as_deref()))
    });
    let city = city(item);
    let country = clean(
        item.country
            .as_ref()
            .and_then(|country| country.name.as_deref()),
    )
    .or_else(|| {
        clean(
            item.country
                .as_ref()
                .and_then(|country| country.code.as_deref()),
        )
    });
    let mut parts: Vec<&str> = Vec::new();
    for part in [district, city, country].into_iter().flatten() {
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn eligibility(item: &Item) -> Eligibility {
    let (workplace, label) = workplace(item);
    let city = city(item);
    let countries = vec![country_code(item)];
    let onsite_city = matches!(workplace, Workplace::Onsite | Workplace::Hybrid)
        .then(|| city.map(str::to_string))
        .flatten();
    let raw = location_label(item);
    let foreign_open =
        workplace == Workplace::Remote && item.accepts_foreign_applications == Some(true);
    let mut evidence = match raw.as_deref() {
        Some(place) => format!("workArrangementOption: {label}; location: {place}"),
        None => format!("workArrangementOption: {label}"),
    };
    if foreign_open {
        evidence.push_str("; acceptsForeignApplications: true");
    }
    Eligibility {
        workplace,
        elsewhere: if foreign_open {
            Elsewhere::Open
        } else {
            Elsewhere::Excluded
        },
        regions: Vec::new(),
        countries,
        onsite_city,
        tz: None,
        confidence: if workplace == Workplace::Unknown {
            0.5
        } else {
            0.9
        },
        method: Method::Source,
        evidence: Some(evidence),
        raw,
    }
}

fn pay(item: &Item) -> Option<Pay> {
    if !item.should_show_salary.unwrap_or(false) {
        return None;
    }
    let salaries = item.salaries.as_ref()?;
    let sourced = item.job_source.as_deref() == Some("SOURCED");
    let salary = if sourced {
        salaries.first()?
    } else {
        salaries
            .iter()
            .find(|salary| salary.salary_type.as_deref() == Some("BASIC"))?
    };
    normalize::pay(
        as_f64(salary.min_amount.as_ref()),
        as_f64(salary.max_amount.as_ref()),
        salary.currency.as_deref(),
        salary.salary_mode.as_deref(),
    )
}

#[derive(Deserialize)]
struct Draft {
    blocks: Vec<DraftBlock>,
}

#[derive(Deserialize)]
struct DraftBlock {
    text: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    depth: Option<u8>,
}

fn description(item: &Item) -> Option<String> {
    let raw = clean(item.description_json_string.as_deref())?;
    if raw == "null" {
        return None;
    }
    let Ok(draft) = serde_json::from_str::<Draft>(raw) else {
        return match serde_json::from_str::<Value>(raw) {
            Ok(Value::String(text)) => clean(Some(&text)).map(str::to_string),
            Ok(_) => None,
            Err(_) => Some(raw.to_string()),
        };
    };
    let mut lines: Vec<String> = Vec::new();
    for block in draft.blocks {
        let text = block.text.unwrap_or_default();
        let trimmed = text.trim_end();
        if trimmed.trim().is_empty() {
            if !lines.last().is_some_and(|line| line.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        let indent = "  ".repeat(usize::from(block.depth.unwrap_or(0)));
        let line = match block.kind.as_deref().unwrap_or("unstyled") {
            "header-one" => format!("# {trimmed}"),
            "header-two" => format!("## {trimmed}"),
            "header-three" => format!("### {trimmed}"),
            "header-four" => format!("#### {trimmed}"),
            "header-five" => format!("##### {trimmed}"),
            "header-six" => format!("###### {trimmed}"),
            "unordered-list-item" => format!("{indent}- {trimmed}"),
            "ordered-list-item" => format!("{indent}1. {trimmed}"),
            "blockquote" => format!("> {trimmed}"),
            "code-block" => format!("    {trimmed}"),
            _ => trimmed.to_string(),
        };
        lines.push(line);
    }
    let out = lines.join("\n").trim().to_string();
    (!out.is_empty()).then_some(out)
}

fn parse_years(value: Option<&Value>) -> Option<u8> {
    let n = as_f64(value)?;
    if !n.is_finite() || !(0.0..=50.0).contains(&n) {
        return None;
    }
    Some(n.floor() as u8)
}

fn experience(item: &Item) -> Option<Experience> {
    let min_years = parse_years(item.min_years_of_experience.as_ref())?;
    let max_years = parse_years(item.max_years_of_experience.as_ref())
        .filter(|&max| max >= min_years && max < 50 && !(min_years == 0 && max == 0));
    let evidence = match max_years {
        Some(max) => format!("Glints: {min_years}-{max} years of experience"),
        None => format!("Glints: {min_years}+ years of experience"),
    };
    Some(Experience {
        min_years,
        max_years,
        method: ExperienceMethod::Source,
        evidence,
    })
}

fn category(item: &Item) -> Option<String> {
    let category = item.hierarchical_job_category.as_ref()?;
    let name = clean(category.name.as_deref())?;
    let mut parents: Vec<&Named> = category
        .parents
        .as_ref()
        .map(|parents| parents.iter().collect())
        .unwrap_or_default();
    parents.sort_by_key(|parent| parent.level.unwrap_or(0));
    let mut names: Vec<&str> = parents
        .iter()
        .filter_map(|parent| clean(parent.name.as_deref()))
        .collect();
    names.push(name);
    crate::categories(names)
}

fn tech_tags(item: &Item) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for entry in item.skills.iter().flatten() {
        let Some(name) = entry
            .skill
            .as_ref()
            .and_then(|skill| clean(skill.name.as_deref()))
        else {
            continue;
        };
        if !tags.iter().any(|tag| tag == name) {
            tags.push(name.to_string());
        }
    }
    tags
}

fn timestamp(value: Option<&str>) -> Option<DateTime<Utc>> {
    let value = clean(value)?;
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(23, 59, 59)
                .map(|time| time.and_utc())
        })
}

pub fn transform(raw: Value) -> anyhow::Result<NewJob> {
    let item: Item = serde_json::from_value(raw.clone())?;
    let id = item.id.trim().to_string();
    if id.is_empty() {
        anyhow::bail!("glints: missing id");
    }
    let title = item.title.trim().to_string();
    if title.is_empty() {
        anyhow::bail!("glints: missing title");
    }
    let company = clean(item.company.name.as_deref())
        .or_else(|| clean(item.company.brand_name.as_deref()))
        .ok_or_else(|| anyhow::anyhow!("glints: missing company"))?
        .to_string();
    let route = if item.job_source.as_deref() == Some("SOURCED") {
        "s"
    } else {
        "jobs"
    };
    let page_url = format!("{BASE}/id/opportunities/{route}/{}", crate::segment(&id));
    let apply_url = clean(item.external_apply_url.as_deref())
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .map(str::to_string)
        .or_else(|| Some(page_url.clone()));
    Ok(NewJob {
        source_id: SOURCE_ID.into(),
        source_job_id: id,
        source_url: page_url.clone(),
        canonical_url: page_url,
        apply_url,
        title,
        company,
        company_logo: None,
        seniority: None,
        category: category(&item),
        employment_type: item
            .kind
            .as_deref()
            .map(normalize::employment_type)
            .filter(|kind| !kind.is_empty()),
        eligibility: eligibility(&item),
        pay: pay(&item),
        tech_tags: tech_tags(&item),
        description_md: description(&item),
        posted_at: timestamp(item.created_at.as_deref()),
        expires_at: timestamp(item.expiry_date.as_deref()),
        visa: None,
        experience: experience(&item),
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_asks_every_type_by_arrangement_bucket() {
        let body = recent_body();
        let vars = body["variables"].as_object().unwrap();
        let query = body["query"].as_str().unwrap();
        let kinds = [
            "FULL_TIME",
            "CONTRACT",
            "PART_TIME",
            "INTERNSHIP",
            "PROJECT_BASED",
        ];
        let arrangements = ["ONSITE", "HYBRID", "REMOTE"];
        let mut index = 0;
        for kind in kinds {
            for arrangement in arrangements {
                let name = format!("b{index}");
                let var = vars.get(&name).unwrap();
                assert_eq!(var["type"], json!([kind]));
                assert_eq!(var["workArrangementOptions"], json!([arrangement]));
                assert_eq!(var["CountryCode"], "ID");
                assert_eq!(var["includeExternalJobs"], false);
                assert_eq!(var["pageSize"], PAGE_SIZE);
                assert_eq!(var["page"], 1);
                assert_eq!(var["sortBy"], "LATEST");
                assert!(
                    query.contains(&format!(
                        "{name}: searchJobsV3(data: ${name}) {{ jobsInPage {{ id updatedAt }} }}"
                    )),
                    "{query}"
                );
                index += 1;
            }
        }
        assert_eq!(index, 15);
        assert_eq!(vars.len(), 15);
        assert!(!query.contains("{{"));
    }

    #[test]
    fn needs_detail_reads_the_recent_updated_at() {
        let raw = json!({ "updatedAt": "2026-12-16T09:00:00Z" });
        assert!(needs_detail(None, Some("2026-12-16T09:00:00Z")));
        assert!(!needs_detail(Some(&raw), Some("2026-12-16T09:00:00Z")));
        assert!(needs_detail(Some(&raw), Some("2026-12-17T09:00:00Z")));
        assert!(needs_detail(Some(&raw), None));
        assert!(!needs_detail(Some(&json!({})), None));
    }
}
