use chrono::{NaiveDate, TimeZone, Utc};
use loker_core::model::{Eligibility, NewJob, Workplace};
use loker_core::normalize::{eligibility_from_text, employment_type};
use serde::Deserialize;
use serde_json::Value;

use crate::{HttpClient, get_json, html_to_md};

const COMPANY_NAME_FIELD: &str = "company_name";
const WORKPLACE_FIELD: &str = "workplace";
const HYBRID: &str = "hybrid";
const LIST_PAGES_AT_MOST: usize = 200;
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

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
    let mut jobs = one_per_shortcode(jobs);
    let in_person = |job: &Value| job.get("telecommuting").and_then(Value::as_bool) != Some(true);
    if jobs.iter().any(in_person) {
        let hybrid = hybrid_shortcodes(client, account).await?;
        for job in jobs.iter_mut().filter(|j| in_person(j)) {
            let listed = job
                .get("shortcode")
                .and_then(Value::as_str)
                .is_some_and(|code| hybrid.contains(code));
            if let (true, Some(fields)) = (listed, job.as_object_mut()) {
                fields.insert(WORKPLACE_FIELD.into(), Value::String(HYBRID.into()));
            }
        }
    }
    Ok(jobs)
}

async fn hybrid_shortcodes(
    client: &HttpClient,
    account: &str,
) -> anyhow::Result<std::collections::HashSet<String>> {
    let url = crate::url(
        "https://apply.workable.com",
        &format!(
            "/api/v3/accounts/{}/jobs",
            crate::segment(&account.to_lowercase())
        ),
    );
    let mut codes = std::collections::HashSet::new();
    let mut token: Option<String> = None;
    for _ in 0..LIST_PAGES_AT_MOST {
        let mut body = serde_json::json!({ WORKPLACE_FIELD: [HYBRID] });
        if let Some(t) = &token {
            body["token"] = Value::String(t.clone());
        }
        let page = crate::post_json(
            client,
            &url,
            ("accept", "application/json"),
            &body,
            LIST_TIMEOUT,
        )
        .await?;
        let results = page
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow::anyhow!("workable:{account}: expected a `results` array"))?;
        codes.extend(
            results
                .iter()
                .filter_map(|j| j.get("shortcode")?.as_str())
                .map(String::from),
        );
        token = page
            .get("nextPage")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(String::from);
        if token.is_none() || results.is_empty() {
            return Ok(codes);
        }
    }
    anyhow::bail!("workable:{account}: more than {LIST_PAGES_AT_MOST} pages of hybrid jobs")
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
    workplace: Option<String>,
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
    #[serde(rename = "countryCode")]
    country_code: Option<String>,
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
    let mut eligibility = if item.telecommuting {
        let stated = format!(
            "{}\n{}",
            item.title,
            description_md.as_deref().unwrap_or("")
        );
        crate::remote_listed("Workable", &text, &stated, true)
    } else if item.workplace.as_deref() == Some(HYBRID) {
        Eligibility {
            workplace: Workplace::Hybrid,
            ..eligibility_from_text(&text, Some(false))
        }
    } else {
        eligibility_from_text(&text, Some(false))
    };
    let structured_codes: Vec<String> = item
        .locations
        .iter()
        .filter_map(|l| l.country_code.as_deref().and_then(crate::alpha2))
        .collect();
    if !structured_codes.is_empty()
        && (!item.telecommuting
            || (!eligibility.names_places()
                && eligibility.elsewhere != loker_core::model::Elsewhere::Open))
    {
        eligibility.countries.extend(structured_codes);
        eligibility.countries.sort();
        eligibility.countries.dedup();
    }

    Ok(NewJob {
        source_id: source_id.into(),
        source_job_id: item.shortcode,
        source_url: item.url.clone(),
        canonical_url: item.url,
        apply_url: item.application_url.filter(|u| !u.is_empty()),
        title: item.title,
        company: item.company_name.unwrap_or_else(|| account.to_string()),
        company_logo: None,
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
            .created_at
            .as_deref()
            .and_then(date)
            .or_else(|| item.published_on.as_deref().and_then(date)),
        expires_at: None,
        visa: None,
        experience: None,
        raw,
    })
}
