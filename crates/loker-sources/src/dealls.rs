use std::collections::HashSet;

use chrono::{DateTime, Utc};
use loker_core::country;
use loker_core::model::{Eligibility, Elsewhere, Method, NewJob, Pay, Workplace};
use loker_core::normalize;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{HttpClient, get_json, get_json_unless_missing, html_to_md, segment};

pub const SOURCE_ID: &str = "dealls";
const BASE: &str = "https://api.sejutacita.id";
const LIST_PATH: &str = "/v1/explore-job/job";
const DETAIL_PATH: &str = "/v1/job-portal/job/public/slug";
const PAGE_SIZE: u32 = 55;
const MAX_PAGES: u32 = 50;
pub const DETAILS_WITHOUT_STORE: usize = 20;

pub async fn fetch(
    client: &HttpClient,
    pages: u32,
    detail_limit: Option<usize>,
) -> anyhow::Result<Vec<Value>> {
    let pages = pages.clamp(1, MAX_PAGES);
    let mut listed: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for page in 1..=pages {
        if page > 1 {
            tokio::time::sleep(crate::HOST_START_GAP).await;
        }
        let mut url = reqwest::Url::parse(&crate::url(BASE, LIST_PATH))?;
        url.query_pairs_mut()
            .append_pair("limit", &PAGE_SIZE.to_string())
            .append_pair("page", &page.to_string())
            .append_pair("status", "active")
            .append_pair("published", "true")
            .append_pair("sortParam", "publishedAt")
            .append_pair("sortBy", "desc");
        let body = get_json(client, url.as_str()).await?;
        let Some(docs) = body.pointer("/data/docs").and_then(Value::as_array) else {
            anyhow::bail!("dealls page {page}: expected a data.docs array");
        };
        if docs.is_empty() {
            break;
        }
        let mut added = 0;
        for job in docs {
            let Some(slug) = job
                .get("slug")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            else {
                continue;
            };
            let key = job
                .get("id")
                .and_then(crate::as_string)
                .unwrap_or_else(|| slug.to_string());
            if !seen.insert(key) {
                continue;
            }
            listed.push(job.clone());
            added += 1;
        }
        let total_pages = body
            .pointer("/data/totalPages")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if added == 0 || (total_pages > 0 && page as u64 >= total_pages) {
            break;
        }
    }
    details(client, listed, detail_limit).await
}

async fn details(
    client: &HttpClient,
    mut listed: Vec<Value>,
    detail_limit: Option<usize>,
) -> anyhow::Result<Vec<Value>> {
    if let Some(limit) = detail_limit {
        listed.truncate(limit);
    }
    if listed.is_empty() {
        return Ok(Vec::new());
    }
    let targets: Vec<(usize, String, String)> = listed
        .iter()
        .enumerate()
        .filter_map(|(i, job)| {
            let slug = job.get("slug").and_then(Value::as_str)?;
            Some((
                i,
                slug.to_string(),
                crate::url(BASE, &format!("{DETAIL_PATH}/{}", segment(slug))),
            ))
        })
        .collect();
    let expected = targets.len();
    let mut fetched: Vec<Option<Value>> = vec![None; listed.len()];
    let mut failed = 0usize;
    let mut last_error: Option<String> = None;
    let mut tasks = crate::Paced::start(
        targets,
        |_| "api.sejutacita.id",
        |(i, slug, url)| {
            let client = client.clone();
            async move { (i, slug, get_json_unless_missing(&client, &url).await) }
        },
    );
    while let Some((_, done)) = tasks.next().await {
        let (i, slug, detail) = done?;
        match detail {
            Ok(value) => fetched[i] = value,
            Err(e) => {
                tracing::warn!(%slug, "dealls: skipping detail: {e:#}");
                failed += 1;
                last_error = Some(format!("{e:#}"));
            }
        }
    }
    if expected > 0 && failed == expected {
        anyhow::bail!(
            "dealls: all {expected} detail requests failed: {}",
            last_error.unwrap_or_default()
        );
    }
    let mut out = Vec::new();
    let mut received = 0usize;
    let mut malformed = 0usize;
    for (listing, detail) in listed.iter_mut().zip(fetched) {
        let Some(detail) = detail else {
            continue;
        };
        received += 1;
        let Some(result) = detail.pointer("/data/result").filter(|r| r.is_object()) else {
            let slug = listing.get("slug").and_then(Value::as_str).unwrap_or("");
            tracing::warn!(%slug, "dealls: detail response missing data.result object");
            malformed += 1;
            continue;
        };
        let closed = result
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let status = result
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("active");
        if closed || status != "active" {
            continue;
        }
        merge(listing, result);
        out.push(compact(listing));
    }
    if received > 0 && malformed == received {
        anyhow::bail!("dealls: all {received} detail responses lacked a data.result object");
    }
    Ok(out)
}

fn merge(listing: &mut Value, detail: &Value) {
    let (Some(target), Some(detail)) = (listing.as_object_mut(), detail.as_object()) else {
        return;
    };
    for (key, value) in detail {
        if value.is_null() {
            continue;
        }
        if key == "company"
            && let (Some(existing), Some(incoming)) = (
                target.get_mut("company").and_then(Value::as_object_mut),
                value.as_object(),
            )
        {
            for (ck, cv) in incoming {
                if cv.is_null() || cv.as_str().is_some_and(|s| s.trim().is_empty()) {
                    continue;
                }
                existing.insert(ck.clone(), cv.clone());
            }
            continue;
        }
        target.insert(key.clone(), value.clone());
    }
}

fn compact(job: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in [
        "id",
        "slug",
        "role",
        "workplaceType",
        "employmentTypes",
        "salaryType",
        "salaryRange",
        "publishedAt",
        "description",
        "responsibilities",
        "requirements",
        "location",
        "city",
        "country",
        "externalPlatformApplyUrl",
    ] {
        if let Some(value) = job.get(key).filter(|value| !value.is_null()) {
            out.insert(key.to_string(), value.clone());
        }
    }
    for key in ["jobRoleCategory", "jobRoleSubCategory"] {
        if let Some(name) = job
            .get(key)
            .and_then(|value| value.get("name"))
            .filter(|value| !value.is_null())
        {
            out.insert(key.to_string(), json!({ "name": name }));
        }
    }
    if let Some(company) = job.get("company") {
        let mut trimmed = serde_json::Map::new();
        for key in ["name", "slug", "sector"] {
            if let Some(value) = company.get(key).filter(|value| !value.is_null()) {
                trimmed.insert(key.to_string(), value.clone());
            }
        }
        out.insert("company".to_string(), Value::Object(trimmed));
    }
    Value::Object(out)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Range {
    start: Option<Value>,
    end: Option<Value>,
}

#[derive(Deserialize)]
struct Place {
    name: Option<String>,
}

#[derive(Deserialize)]
struct Location {
    city: Option<Place>,
    country: Option<Place>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

#[derive(Deserialize)]
struct Company {
    name: String,
    slug: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: Value,
    role: String,
    slug: String,
    workplace_type: Option<String>,
    employment_types: Option<Vec<String>>,
    salary_type: Option<String>,
    salary_range: Option<Range>,
    published_at: Option<String>,
    description: Option<String>,
    responsibilities: Option<String>,
    requirements: Option<String>,
    location: Option<Location>,
    city: Option<Place>,
    country: Option<Place>,
    external_platform_apply_url: Option<String>,
    job_role_category: Option<Named>,
    job_role_sub_category: Option<Named>,
    company: Company,
}

fn place(place: Option<&Place>) -> Option<&str> {
    place
        .and_then(|place| place.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn workplace(kind: Option<&str>) -> Workplace {
    match kind.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "remote" => Workplace::Remote,
        "hybrid" => Workplace::Hybrid,
        "onsite" | "on-site" | "on_site" => Workplace::Onsite,
        _ => Workplace::Unknown,
    }
}

fn eligibility(item: &Item) -> Eligibility {
    let workplace = workplace(item.workplace_type.as_deref());
    let city = item
        .location
        .as_ref()
        .and_then(|location| place(location.city.as_ref()))
        .or_else(|| place(item.city.as_ref()));
    let country_name = item
        .location
        .as_ref()
        .and_then(|location| place(location.country.as_ref()))
        .or_else(|| place(item.country.as_ref()));
    let mut countries: Vec<String> = country_name
        .and_then(country::to_alpha2)
        .map(|code| vec![code.to_string()])
        .unwrap_or_default();
    if country_name.is_none() {
        countries.push("ID".into());
    }
    let onsite_city = matches!(workplace, Workplace::Onsite | Workplace::Hybrid)
        .then(|| {
            city.filter(|c| {
                !country_name.is_some_and(|cn| c.eq_ignore_ascii_case(cn))
                    && country::to_alpha2(c).is_none()
            })
            .map(str::to_string)
        })
        .flatten();
    let raw = match (city, country_name) {
        (Some(city), Some(country)) => Some(format!("{city}, {country}")),
        (Some(city), None) => Some(city.to_string()),
        (None, Some(country)) => Some(country.to_string()),
        (None, None) => None,
    };
    let label = item
        .workplace_type
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .unwrap_or("missing");
    let evidence = match &raw {
        Some(place) => format!("workplaceType: {label}; location: {place}"),
        None => format!("workplaceType: {label}"),
    };
    Eligibility {
        workplace,
        elsewhere: Elsewhere::Excluded,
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

const MIN_MONTHLY_IDR: f64 = 100_000.0;

fn pay(item: &Item) -> Option<Pay> {
    if item.salary_type.as_deref().is_some_and(|kind| {
        matches!(
            kind.trim().to_ascii_lowercase().as_str(),
            "unpaid" | "negotiable" | "competitive" | "hidden" | "undisclosed"
        )
    }) {
        return None;
    }
    let range = item.salary_range.as_ref()?;
    let min = crate::as_f64(range.start.as_ref()).filter(|v| *v >= MIN_MONTHLY_IDR);
    let max = crate::as_f64(range.end.as_ref()).filter(|v| *v >= MIN_MONTHLY_IDR);
    normalize::pay(min, max, Some("IDR"), Some("MONTH"))
}

fn description(item: &Item) -> anyhow::Result<Option<String>> {
    let mut html = String::new();
    for (heading, part) in [
        ("", item.description.as_deref()),
        ("Responsibilities", item.responsibilities.as_deref()),
        ("Requirements", item.requirements.as_deref()),
    ] {
        let Some(part) = part.map(str::trim).filter(|part| !part.is_empty()) else {
            continue;
        };
        if !heading.is_empty() {
            html.push_str("<h3>");
            html.push_str(heading);
            html.push_str("</h3>");
        }
        html.push_str(part);
    }
    html_to_md(Some(&html))
}

pub fn transform(raw: Value) -> anyhow::Result<NewJob> {
    let item: Item = serde_json::from_value(raw.clone())?;
    let id = crate::as_string(&item.id)
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow::anyhow!("dealls: missing id"))?;
    let title = item.role.trim().to_string();
    let company = item.company.name.trim().to_string();
    let slug = item.slug.trim();
    if slug.is_empty() {
        anyhow::bail!("dealls: missing slug");
    }
    let company_slug = item
        .company
        .slug
        .as_deref()
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .ok_or_else(|| anyhow::anyhow!("dealls: missing company slug"))?;
    let page_url = format!(
        "https://dealls.com/loker/{}~{}",
        segment(slug),
        segment(company_slug)
    );
    let apply_url = item
        .external_platform_apply_url
        .as_deref()
        .map(str::trim)
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .map(str::to_string)
        .or_else(|| Some(page_url.clone()));
    let posted_at = item
        .published_at
        .as_deref()
        .and_then(|date| DateTime::parse_from_rfc3339(date.trim()).ok())
        .map(|date| date.with_timezone(&Utc));
    let eligibility = eligibility(&item);
    let pay = pay(&item);
    let description_md = description(&item)?;
    let seniority = None;
    let category = crate::categories(
        [
            item.job_role_category
                .as_ref()
                .and_then(|category| category.name.as_deref()),
            item.job_role_sub_category
                .as_ref()
                .and_then(|category| category.name.as_deref()),
        ]
        .into_iter()
        .flatten(),
    );
    let employment_type = item
        .employment_types
        .as_deref()
        .and_then(|types| {
            types
                .iter()
                .map(|kind| kind.trim())
                .find(|kind| !kind.is_empty())
        })
        .map(normalize::employment_type);
    Ok(NewJob {
        source_id: SOURCE_ID.into(),
        source_job_id: id,
        source_url: page_url.clone(),
        canonical_url: page_url,
        apply_url,
        title,
        company,
        company_logo: None,
        seniority,
        category,
        employment_type,
        eligibility,
        pay,
        tech_tags: Vec::new(),
        description_md,
        posted_at,
        expires_at: None,
        visa: None,
        experience: None,
        raw,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn merge_preserves_listing_company_slug_and_sector() {
        let mut listing = json!({
            "company": { "name": "PT Contoh", "slug": "pt-contoh", "sector": "Fintech" }
        });
        let detail = json!({
            "company": { "name": "PT Contoh", "slug": null, "description": "<p>About</p>" }
        });
        super::merge(&mut listing, &detail);
        let compacted = super::compact(&listing);
        assert_eq!(compacted["company"]["slug"], "pt-contoh");
        assert_eq!(compacted["company"]["sector"], "Fintech");
        assert!(compacted["company"].get("description").is_none());
    }
}
