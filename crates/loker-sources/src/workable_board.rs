use chrono::{NaiveDate, TimeZone, Utc};
use loker_core::model::NewJob;
use loker_core::normalize::{eligibility_from_text, employment_type};
use serde::Deserialize;
use serde_json::Value;

use crate::{HttpClient, get_json, html_to_md};

const COMPANY_NAME_FIELD: &str = "company_name";

pub async fn fetch(client: &HttpClient, account: &str) -> anyhow::Result<Vec<Value>> {
    let url = crate::url(
        "https://apply.workable.com",
        &format!(
            "/api/v1/widget/accounts/{}?details=true",
            crate::segment(&account.to_lowercase())
        ),
    );
    let mut body = get_json(client, &url).await?;
    let company = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string);
    let mut jobs = match body.get_mut("jobs").map(Value::take) {
        Some(Value::Array(jobs)) => jobs,
        _ => anyhow::bail!("expected a `jobs` array"),
    };
    if let Some(company) = company {
        for job in jobs.iter_mut().filter_map(Value::as_object_mut) {
            job.insert(COMPANY_NAME_FIELD.into(), Value::String(company.clone()));
        }
    }
    Ok(one_per_shortcode(jobs))
}

pub fn one_per_shortcode(jobs: Vec<Value>) -> Vec<Value> {
    let mut merged: Vec<Value> = Vec::new();
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for job in jobs {
        let Some(code) = job
            .get("shortcode")
            .and_then(Value::as_str)
            .map(String::from)
        else {
            merged.push(job);
            continue;
        };
        match at.get(&code) {
            None => {
                at.insert(code, merged.len());
                merged.push(job);
            }
            Some(&i) => {
                let more = job
                    .get("locations")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if let Some(locations) = merged[i]
                    .as_object_mut()
                    .map(|o| {
                        o.entry("locations")
                            .or_insert_with(|| Value::Array(Vec::new()))
                    })
                    .and_then(Value::as_array_mut)
                {
                    for location in more {
                        if !locations.contains(&location) {
                            locations.push(location);
                        }
                    }
                }
            }
        }
    }
    merged
}

#[derive(Deserialize)]
struct Item {
    shortcode: String,
    title: String,
    company_name: Option<String>,
    url: String,
    application_url: Option<String>,
    description: Option<String>,
    employment_type: Option<String>,
    #[serde(default)]
    telecommuting: bool,
    department: Option<String>,
    function: Option<String>,
    experience: Option<String>,
    published_on: Option<String>,
    created_at: Option<String>,
    country: Option<String>,
    city: Option<String>,
    state: Option<String>,
    #[serde(default)]
    locations: Vec<Location>,
}

#[derive(Deserialize)]
struct Location {
    city: Option<String>,
    region: Option<String>,
    country: Option<String>,
}

fn place(parts: [Option<&str>; 3]) -> Option<String> {
    let mut named: Vec<&str> = Vec::new();
    for part in parts.into_iter().flatten().map(str::trim) {
        if !part.is_empty() && named.last() != Some(&part) {
            named.push(part);
        }
    }
    (!named.is_empty()).then(|| named.join(", "))
}

fn level(experience: &str) -> Option<&'static str> {
    match experience.trim() {
        "Internship" => Some("internship"),
        "Entry level" => Some("entry level"),
        "Director" => Some("director"),
        "Executive" => Some("executive"),
        _ => None,
    }
}

fn date(s: &str) -> Option<chrono::DateTime<Utc>> {
    let day = NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()?;
    Utc.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).single()
}

pub fn transform(source_id: &str, account: &str, raw: Value) -> anyhow::Result<NewJob> {
    let item: Item = serde_json::from_value(raw.clone())?;

    let mut places: Vec<String> = item
        .locations
        .iter()
        .filter_map(|l| place([l.city.as_deref(), l.region.as_deref(), l.country.as_deref()]))
        .collect();
    if places.is_empty() {
        places.extend(place([
            item.city.as_deref(),
            item.state.as_deref(),
            item.country.as_deref(),
        ]));
    }
    places.dedup();
    let text = places.join("; ");

    let description_md = html_to_md(item.description.as_deref())?;
    let eligibility = if item.telecommuting {
        let stated = format!(
            "{}\n{}",
            item.title,
            description_md.as_deref().unwrap_or("")
        );
        crate::remote_listed("Workable", &text, &stated, true)
    } else {
        eligibility_from_text(&text, Some(false))
    };

    Ok(NewJob {
        source_id: source_id.into(),
        source_job_id: item.shortcode,
        source_url: item.url.clone(),
        canonical_url: item.url,
        apply_url: item.application_url.filter(|u| !u.is_empty()),
        title: item.title,
        company: item.company_name.unwrap_or_else(|| account.to_string()),
        seniority: item.experience.as_deref().and_then(level).map(String::from),
        category: crate::categories(
            [item.department.as_deref(), item.function.as_deref()]
                .into_iter()
                .flatten(),
        ),
        employment_type: item
            .employment_type
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .map(employment_type),
        eligibility,
        pay: None,
        tech_tags: Vec::new(),
        description_md,
        posted_at: item
            .published_on
            .as_deref()
            .or(item.created_at.as_deref())
            .and_then(date),
        expires_at: None,
        visa: None,
        experience: None,
        raw,
    })
}
