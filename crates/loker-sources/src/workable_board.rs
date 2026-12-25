use chrono::{NaiveDate, TimeZone, Utc};
use loker_core::model::{Eligibility, NewJob, Workplace};
use loker_core::normalize::{eligibility_from_text, employment_type};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::{RawValue, to_raw_value};

use crate::{HttpClient, get_text, html_to_md};

const COMPANY_NAME_FIELD: &str = "company_name";
const WORKPLACE_FIELD: &str = "workplace";
const HYBRID: &str = "hybrid";
const LIST_PAGES_AT_MOST: usize = 200;
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Deserialize)]
struct Envelope {
    name: Option<String>,
    jobs: Option<Vec<Box<RawValue>>>,
}

#[derive(Deserialize)]
struct JobStub {
    shortcode: Option<String>,
    #[serde(default)]
    telecommuting: bool,
}

pub(crate) async fn fetch_raw(
    client: &HttpClient,
    account: &str,
) -> anyhow::Result<Vec<Box<RawValue>>> {
    use anyhow::Context;
    let url = crate::url(
        "https://apply.workable.com",
        &format!(
            "/api/v1/widget/accounts/{}?details=true",
            crate::segment(&account.to_lowercase())
        ),
    );
    let body = get_text(client, &url).await?;
    let env: Envelope =
        serde_json::from_str(&body).with_context(|| format!("GET {url}: not JSON"))?;
    drop(body);
    let company = env
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string);
    let raw_jobs = env
        .jobs
        .ok_or_else(|| anyhow::anyhow!("expected a `jobs` array"))?;
    let mut seen_codes = std::collections::HashSet::with_capacity(raw_jobs.len());
    let mut has_dups = false;
    let mut any_in_person = false;
    for raw in &raw_jobs {
        if let Ok(stub) = serde_json::from_str::<JobStub>(raw.get()) {
            if !stub.telecommuting {
                any_in_person = true;
            }
            if let Some(code) = stub.shortcode
                && !seen_codes.insert(code)
            {
                has_dups = true;
            }
        } else {
            any_in_person = true;
            has_dups = true;
        }
    }
    drop(seen_codes);
    let hybrid = if any_in_person {
        hybrid_shortcodes(client, account).await?
    } else {
        std::collections::HashSet::new()
    };
    let stamp = |job: &mut Value| {
        let Some(fields) = job.as_object_mut() else {
            return;
        };
        if let Some(company) = &company {
            fields.insert(COMPANY_NAME_FIELD.into(), Value::String(company.clone()));
        }
        let in_person = fields.get("telecommuting").and_then(Value::as_bool) != Some(true);
        if in_person
            && fields
                .get("shortcode")
                .and_then(Value::as_str)
                .is_some_and(|code| hybrid.contains(code))
        {
            fields.insert(WORKPLACE_FIELD.into(), Value::String(HYBRID.into()));
        }
    };
    if !has_dups {
        let mut out = Vec::with_capacity(raw_jobs.len());
        for raw in raw_jobs {
            if company.is_none() && hybrid.is_empty() {
                out.push(raw);
            } else {
                let mut v: Value = serde_json::from_str(raw.get())?;
                stamp(&mut v);
                out.push(to_raw_value(&v)?);
            }
        }
        return Ok(out);
    }
    let mut parsed = Vec::with_capacity(raw_jobs.len());
    for raw in raw_jobs {
        parsed.push(serde_json::from_str::<Value>(raw.get())?);
    }
    let merged = one_per_shortcode(parsed);
    let mut out = Vec::with_capacity(merged.len());
    for mut v in merged {
        stamp(&mut v);
        out.push(to_raw_value(&v)?);
    }
    Ok(out)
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
