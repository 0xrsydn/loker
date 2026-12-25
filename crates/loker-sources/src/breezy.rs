use std::collections::HashMap;
use std::sync::Arc;

use chrono::DateTime;
use loker_core::eligibility_text;
use loker_core::model::{Eligibility, Elsewhere, NewJob, Workplace};
use loker_core::normalize::{eligibility_from_text, employment_type};
use loker_core::pay_text::pay_from_text;
use loker_core::store::Store;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::{HttpClient, get_json, get_text, html_to_md};

const DESCRIPTION_FIELD: &str = "_description_html";
const DETAILS_IN_FLIGHT: usize = 4;
const DETAILS_WITHOUT_STORE: usize = 20;
const SAME_POSTING: [&str; 7] = [
    "id",
    "name",
    "url",
    "published_date",
    "salary",
    "location",
    "locations",
];

pub async fn fetch(
    client: &HttpClient,
    board: &str,
    source_id: &str,
    store: Option<&Store>,
) -> anyhow::Result<Vec<Value>> {
    let host = format!("{}.breezy.hr", board.to_lowercase());
    let body = get_json(client, &crate::host_url(&host, "/json")).await?;
    let Value::Array(listed) = body else {
        anyhow::bail!("expected a JSON array of positions");
    };
    let stored = match store {
        Some(store) => {
            let ids: Vec<String> = listed
                .iter()
                .filter_map(|p| p.get("id").and_then(Value::as_str).map(String::from))
                .collect();
            Some(store.live_raw_ids(source_id, &ids).await?)
        }
        None => None,
    };
    details(client, &host, listed, stored).await
}

async fn details(
    client: &HttpClient,
    host: &str,
    listed: Vec<Value>,
    stored: Option<HashMap<String, Value>>,
) -> anyhow::Result<Vec<Value>> {
    let fetch_cap = match &stored {
        Some(_) => usize::MAX,
        None => DETAILS_WITHOUT_STORE,
    };
    let mut stored = stored.unwrap_or_default();
    let mut out: Vec<Option<Value>> = listed.into_iter().map(Some).collect();
    let slots = Arc::new(Semaphore::new(DETAILS_IN_FLIGHT));
    let mut tasks = JoinSet::new();
    let mut fetched = 0usize;

    for (i, slot) in out.iter_mut().enumerate() {
        let Some(posting) = slot.as_ref() else {
            continue;
        };
        let Some(id) = posting.get("id").and_then(Value::as_str) else {
            continue;
        };
        if stored.get(id).is_some_and(|s| unchanged(posting, s)) {
            *slot = stored.remove(id);
            continue;
        }
        if fetched >= fetch_cap {
            continue;
        }
        let path = detail_path(posting, id);
        fetched += 1;
        let client = client.clone();
        let slots = slots.clone();
        let url = crate::host_url(host, &path);
        tasks.spawn(async move {
            let _permit = slots.acquire_owned().await;
            (i, get_text(&client, &url).await)
        });
    }
    drop(stored);

    while let Some(done) = tasks.join_next().await {
        let (i, html) = done?;
        if let Ok(html) = html
            && let Some(desc) = extract_description_html(&html)
            && let Some(obj) = out[i].as_mut().and_then(Value::as_object_mut)
        {
            obj.insert(DESCRIPTION_FIELD.into(), Value::String(desc));
        }
    }

    Ok(out.into_iter().flatten().collect())
}

fn detail_path(posting: &Value, id: &str) -> String {
    if let Some(raw_url) = posting.get("url").and_then(Value::as_str)
        && let Ok(parsed) = reqwest::Url::parse(raw_url)
    {
        let p = parsed.path();
        if !p.is_empty() && p != "/" {
            return p.to_string();
        }
    }
    let friendly = posting
        .get("friendly_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(id);
    format!("/p/{}", crate::segment(friendly))
}

fn unchanged(listed: &Value, stored: &Value) -> bool {
    stored.get(DESCRIPTION_FIELD).is_some()
        && SAME_POSTING.iter().all(|k| listed.get(k) == stored.get(k))
}

pub fn extract_description_html(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut search = 0;
    while let Some(rel) = lower[search..].find("<div") {
        let tag_start = search + rel;
        let tag_end = html[tag_start..].find('>')? + tag_start;
        let open_tag = &lower[tag_start..=tag_end];
        search = tag_end + 1;
        if !has_description_class(open_tag) {
            continue;
        }
        let body_start = tag_end + 1;
        let mut depth = 1usize;
        let mut pos = body_start;
        while pos < lower.len() {
            let next_open = lower[pos..].find("<div").map(|o| pos + o);
            let next_close = lower[pos..].find("</div").map(|c| pos + c);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    let end = html[o..].find('>')? + o;
                    if is_div_tag(&lower[o..=end]) && !lower[o..=end].ends_with("/>") {
                        depth += 1;
                    }
                    pos = end + 1;
                }
                (_, Some(c)) => {
                    let end = html[c..].find('>')? + c;
                    depth -= 1;
                    if depth == 0 {
                        let inner = html[body_start..c].trim();
                        return (!inner.is_empty()).then(|| inner.to_string());
                    }
                    pos = end + 1;
                }
                _ => break,
            }
        }
        return None;
    }
    None
}

fn is_div_tag(tag_lower: &str) -> bool {
    tag_lower
        .as_bytes()
        .get(4)
        .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
}

fn has_description_class(tag_lower: &str) -> bool {
    if !is_div_tag(tag_lower) {
        return false;
    }
    for quote in ['"', '\''] {
        let needle = format!("class={quote}");
        if let Some(pos) = tag_lower.find(&needle) {
            let rest = &tag_lower[pos + needle.len()..];
            if let Some(end) = rest.find(quote) {
                return rest[..end]
                    .split_whitespace()
                    .any(|cls| cls == "description");
            }
        }
    }
    false
}

#[derive(Deserialize)]
struct Item {
    id: String,
    name: String,
    url: Option<String>,
    published_date: Option<String>,
    #[serde(rename = "type")]
    kind: Option<Named>,
    location: Option<Location>,
    #[serde(default)]
    locations: Vec<Location>,
    department: Option<String>,
    salary: Option<String>,
    company: Option<CompanyInfo>,
    #[serde(rename = "_description_html")]
    description_html: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    id: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct Location {
    country: Option<Named>,
    state: Option<Named>,
    city: Option<String>,
    name: Option<String>,
    #[serde(default)]
    is_remote: bool,
    remote_details: Option<RemoteDetails>,
}

#[derive(Deserialize)]
struct RemoteDetails {
    value: Option<String>,
}

#[derive(Deserialize)]
struct CompanyInfo {
    name: Option<String>,
    logo_url: Option<String>,
}

fn format_location(loc: &Location) -> Option<String> {
    let city = loc
        .city
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("any"));
    let state = loc
        .state
        .as_ref()
        .and_then(|s| s.name.as_deref().or(s.id.as_deref()))
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("any"));
    let country = loc.country.as_ref().and_then(|c| {
        c.name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("any"))
            .map(String::from)
            .or_else(|| c.id.as_deref().and_then(crate::alpha2))
    });

    let mut parts: Vec<&str> = Vec::new();
    for part in [city, state, country.as_deref()].into_iter().flatten() {
        if parts.last() != Some(&part) {
            parts.push(part);
        }
    }
    if !parts.is_empty() {
        return Some(parts.join(", "));
    }
    loc.name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("any"))
        .map(String::from)
}

pub fn transform(source_id: &str, board: &str, raw: Value) -> anyhow::Result<NewJob> {
    let item: Item = serde_json::from_value(raw.clone())?;
    let board = board.to_lowercase();
    let canonical = item
        .url
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| format!("https://{board}.breezy.hr/p/{}", item.id));
    let apply_url = Some(format!("{}/apply", canonical.trim_end_matches('/')));

    let mut places: Vec<String> = item.locations.iter().filter_map(format_location).collect();
    if places.is_empty()
        && let Some(loc) = item.location.as_ref().and_then(format_location)
    {
        places.push(loc);
    }
    places.dedup();
    let text = places.join("; ");

    let description_md = html_to_md(item.description_html.as_deref())?;
    let stated = format!("{}\n{}", item.name, description_md.as_deref().unwrap_or(""));

    let remote_mode = item
        .location
        .as_ref()
        .and_then(|l| l.remote_details.as_ref())
        .and_then(|r| r.value.as_deref())
        .or_else(|| {
            item.locations
                .iter()
                .find_map(|l| l.remote_details.as_ref()?.value.as_deref())
        });
    let any_remote = item.location.as_ref().is_some_and(|l| l.is_remote)
        || item.locations.iter().any(|l| l.is_remote);

    let mut eligibility = match remote_mode {
        Some("remote") => {
            if let Some(s) = eligibility_text::stated(&stated)
                && !s.only_cities
                && (!s.countries.is_empty() || !s.regions.is_empty())
            {
                let named = [s.regions, s.countries].concat().join("; ");
                Eligibility {
                    raw: Some("Remote (any location)".into()),
                    evidence: Some(format!(
                        "description: {}",
                        s.evidence.join(" … ").chars().take(280).collect::<String>()
                    )),
                    ..eligibility_from_text(&named, Some(true))
                }
            } else {
                Eligibility {
                    raw: Some("Remote (any location)".into()),
                    elsewhere: Elsewhere::Open,
                    evidence: Some("Breezy: remote (any location)".into()),
                    ..eligibility_from_text("", Some(true))
                }
            }
        }
        Some("remote-location") => crate::remote_listed("Breezy", &text, &stated, true),
        Some("hybrid") => Eligibility {
            workplace: Workplace::Hybrid,
            ..eligibility_from_text(&text, Some(false))
        },
        _ if any_remote => crate::remote_listed("Breezy", &text, &stated, true),
        _ => eligibility_from_text(&text, Some(false)),
    };
    let structured_codes: Vec<String> = if !item.locations.is_empty() {
        item.locations
            .iter()
            .filter_map(|l| l.country.as_ref()?.id.as_deref().and_then(crate::alpha2))
            .collect()
    } else {
        item.location
            .as_ref()
            .and_then(|l| l.country.as_ref()?.id.as_deref().and_then(crate::alpha2))
            .into_iter()
            .collect()
    };
    let remote_any = remote_mode == Some("remote");
    let physical = remote_mode == Some("hybrid") || (remote_mode.is_none() && !any_remote);
    if !structured_codes.is_empty()
        && !remote_any
        && (physical || (!eligibility.names_places() && eligibility.elsewhere != Elsewhere::Open))
    {
        eligibility.countries.extend(structured_codes);
        eligibility.countries.sort();
        eligibility.countries.dedup();
    }

    let company = item
        .company
        .as_ref()
        .and_then(|c| c.name.as_deref())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .unwrap_or(board);
    let company_logo = item
        .company
        .as_ref()
        .and_then(|c| c.logo_url.clone())
        .filter(|u| !u.trim().is_empty());

    let emp_type = item
        .kind
        .as_ref()
        .and_then(|k| k.name.as_deref().or(k.id.as_deref()))
        .map(employment_type);

    let pay = item
        .salary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(pay_from_text);

    Ok(NewJob {
        source_id: source_id.into(),
        source_job_id: item.id,
        source_url: canonical.clone(),
        canonical_url: canonical,
        apply_url,
        title: item.name,
        company,
        company_logo,
        seniority: None,
        category: crate::categories(item.department.as_deref()),
        employment_type: emp_type,
        eligibility,
        pay,
        tech_tags: Vec::new(),
        description_md,
        posted_at: item
            .published_date
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.to_utc()),
        expires_at: None,
        visa: None,
        experience: None,
        raw,
    })
}
