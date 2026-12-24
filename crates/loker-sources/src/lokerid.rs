use std::collections::HashSet;

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use loker_core::model::{Eligibility, Elsewhere, Method, NewJob, Workplace};
use loker_core::normalize;
use serde::Deserialize;
use serde_json::Value;

use crate::{HttpClient, get_json, get_json_unless_missing, html_to_md};

pub const SOURCE_ID: &str = "lokerid";
const BASE: &str = "https://www.loker.id";
const LIST_PATH: &str = "/cari-lowongan-kerja";
const LIST_DATA: &str = "routes%2F_lowongan.cari-lowongan-kerja.%28page%29.%28%24number_page%29";
const DETAIL_DATA: &str =
    "routes%2F%24parent_category.%28%24child_category%29.%24jobslug%5B.%5Dhtml";
const MAX_PAGES: u32 = 20;
pub const VERIFY_DETAILS: usize = 20;

pub async fn fetch(
    client: &HttpClient,
    pages: u32,
    max_details: Option<usize>,
) -> anyhow::Result<Vec<Value>> {
    let pages = pages.clamp(1, MAX_PAGES);
    let mut listed: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for page in 1..=pages {
        if page > 1 {
            tokio::time::sleep(crate::HOST_START_GAP).await;
        }
        let path = if page == 1 {
            format!("{LIST_PATH}?_data={LIST_DATA}")
        } else {
            format!("{LIST_PATH}/page/{page}?_data={LIST_DATA}")
        };
        let body = get_json(client, &crate::url(BASE, &path)).await?;
        let jobs = body
            .get("jobs")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow::anyhow!("loker.id: expected a `jobs` array"))?;
        if jobs.is_empty() {
            break;
        }
        for job in jobs {
            if let Some(id) = job.get("id").and_then(crate::as_string)
                && !seen.insert(id)
            {
                continue;
            }
            listed.push(job.clone());
        }
        let last_page = body.pointer("/meta/last_page").and_then(Value::as_u64);
        if last_page.is_some_and(|last| page as u64 >= last) {
            break;
        }
    }
    if let Some(limit) = max_details {
        listed.truncate(limit);
    }
    details(client, listed).await
}

async fn details(client: &HttpClient, listed: Vec<Value>) -> anyhow::Result<Vec<Value>> {
    let targets: Vec<(usize, String)> = listed
        .iter()
        .enumerate()
        .filter_map(|(i, job)| {
            page_path(job).map(|path| {
                (
                    i,
                    format!("{}?_data={DETAIL_DATA}", crate::url(BASE, &path)),
                )
            })
        })
        .collect();
    let total_targets = targets.len();
    let mut fetched: Vec<Option<Value>> = vec![None; listed.len()];
    let mut failed = 0usize;
    let mut last_error: Option<anyhow::Error> = None;
    let mut tasks = crate::Paced::start(
        targets,
        |_| "www.loker.id",
        |(i, url)| {
            let client = client.clone();
            async move { (i, url.clone(), get_json_unless_missing(&client, &url).await) }
        },
    );
    while let Some((_, done)) = tasks.next().await {
        let (i, url, detail) = done?;
        match detail {
            Ok(Some(detail)) => fetched[i] = Some(detail),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(%url, "loker.id: skipping job detail: {e:#}");
                failed += 1;
                last_error = Some(e);
            }
        }
    }
    if total_targets > 0 && failed == total_targets {
        return Err(
            last_error.unwrap_or_else(|| anyhow::anyhow!("loker.id: all detail requests failed"))
        );
    }
    let mut out = Vec::with_capacity(listed.len());
    for (mut listing, detail) in listed.into_iter().zip(fetched) {
        if let Some(detail) = detail {
            merge(&mut listing, detail);
            out.push(listing);
        }
    }
    Ok(out)
}

fn merge(listing: &mut Value, mut detail: Value) {
    let Some(detail) = detail.as_object_mut() else {
        return;
    };
    let Some(target) = listing.as_object_mut() else {
        return;
    };
    if let Some(Value::Object(job)) = detail.remove("job") {
        target.extend(job.into_iter().filter(|(_, value)| !value.is_null()));
    }
    if let Some(company) = detail.remove("company").filter(|c| !c.is_null()) {
        target.insert("company".into(), company);
    }
}

fn page_path(job: &Value) -> Option<String> {
    let slug = job.get("slug").and_then(Value::as_str)?.trim();
    if slug.is_empty() {
        return None;
    }
    let category = job.get("categories").and_then(Value::as_array)?.first()?;
    let child = category.get("slug").and_then(Value::as_str)?.trim();
    if child.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(parent) = category
        .pointer("/parent/slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(crate::segment(parent));
    }
    parts.push(crate::segment(child));
    parts.push(crate::segment(&format!("{slug}.html")));
    Some(format!("/{}", parts.join("/")))
}

#[derive(Deserialize)]
struct Label {
    name: Option<String>,
    slug: Option<String>,
}

#[derive(Deserialize)]
struct Category {
    name: Option<String>,
    parent: Option<Label>,
}

#[derive(Deserialize)]
struct Location {
    name: Option<String>,
}

#[derive(Deserialize)]
struct Company {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LdJson {
    date_posted: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    id: Option<Value>,
    title: String,
    company_name: Option<String>,
    company: Option<Company>,
    category: Option<String>,
    job_type: Option<String>,
    level: Option<Label>,
    #[serde(default)]
    categories: Vec<Category>,
    #[serde(default)]
    types: Vec<Label>,
    #[serde(default)]
    locations: Vec<Location>,
    #[serde(default)]
    job_skills: Vec<Label>,
    job_location_type: Option<Label>,
    is_remote: Option<bool>,
    is_hide_salary: Option<bool>,
    salary_min: Option<Value>,
    salary_max: Option<Value>,
    published_at: Option<String>,
    post_date: Option<String>,
    ld_json: Option<LdJson>,
    job_description: Option<String>,
    qualifications: Option<String>,
    responsibilities: Option<String>,
    job_benefits: Option<String>,
    content: Option<String>,
    location: Option<String>,
}

fn seniority(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    (!matches!(
        lower.as_str(),
        "staff / officer" | "staff officer" | "staff" | "staf"
    ))
    .then_some(lower)
}

fn employment_type(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mapped = match name.to_ascii_lowercase().as_str() {
        "full time" | "full-time" | "fulltime" => "full_time",
        "part time" | "part-time" | "parttime" => "part_time",
        "kontrak" => "contract",
        "magang" => "internship",
        "freelance" => "contract",
        _ => return Some(normalize::employment_type(name)),
    };
    Some(mapped.to_string())
}

fn eligibility(item: &Item) -> Eligibility {
    let location_type = item.job_location_type.as_ref();
    let slug = location_type
        .and_then(|t| t.slug.as_deref())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let name = location_type
        .and_then(|t| t.name.as_deref())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let workplace = if slug == "hybrid" || name == "hybrid" {
        Workplace::Hybrid
    } else if item.is_remote == Some(true) || slug == "remote" || name == "remote" {
        Workplace::Remote
    } else if slug == "dikantor" || name == "dikantor" || item.is_remote == Some(false) {
        Workplace::Onsite
    } else {
        Workplace::Unknown
    };
    let onsite_city = matches!(workplace, Workplace::Onsite | Workplace::Hybrid)
        .then(|| {
            item.locations
                .iter()
                .find_map(|l| l.name.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                .map(str::to_string)
        })
        .flatten();
    let raw = item
        .location
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            item.locations
                .first()
                .and_then(|l| l.name.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
    let label = location_type.and_then(|t| t.name.as_deref().or(t.slug.as_deref()));
    let evidence = match (label, item.is_remote) {
        (Some(label), Some(remote)) => format!("job_location_type: {label}; is_remote: {remote}"),
        (Some(label), None) => format!("job_location_type: {label}"),
        (None, Some(remote)) => format!("is_remote: {remote}"),
        (None, None) => "loker.id location fields".to_string(),
    };
    Eligibility {
        workplace,
        elsewhere: Elsewhere::Excluded,
        regions: Vec::new(),
        countries: vec!["ID".to_string()],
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

fn rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .map(|t| t.to_utc())
}

fn jakarta_date(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Some(t) = rfc3339(s) {
        return Some(t);
    }
    let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok()?;
    FixedOffset::east_opt(7 * 3600)?
        .from_local_datetime(&naive)
        .single()
        .map(|t| t.to_utc())
}

fn posted_at(item: &Item) -> Option<DateTime<Utc>> {
    item.ld_json
        .as_ref()
        .and_then(|l| l.date_posted.as_deref())
        .and_then(rfc3339)
        .or_else(|| item.published_at.as_deref().and_then(jakarta_date))
        .or_else(|| item.post_date.as_deref().and_then(jakarta_date))
}

fn description(item: &Item) -> anyhow::Result<Option<String>> {
    if let Some(md) = html_to_md(item.ld_json.as_ref().and_then(|l| l.description.as_deref()))? {
        return Ok(Some(md));
    }
    let body = item
        .job_description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.content
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let html = [
        body,
        item.qualifications.as_deref(),
        item.responsibilities.as_deref(),
        item.job_benefits.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n");
    html_to_md(Some(&html))
}

fn pay(item: &Item) -> Option<loker_core::model::Pay> {
    if item.is_hide_salary == Some(true) {
        return None;
    }
    normalize::pay(
        crate::as_f64(item.salary_min.as_ref()),
        crate::as_f64(item.salary_max.as_ref()),
        Some("IDR"),
        Some("MONTH"),
    )
}

pub fn transform(raw: Value) -> anyhow::Result<NewJob> {
    let path = page_path(&raw).ok_or_else(|| anyhow::anyhow!("loker.id: missing job URL parts"))?;
    let page_url = format!("{BASE}{path}");
    let item: Item = serde_json::from_value(raw.clone())?;
    let id = item
        .id
        .as_ref()
        .and_then(crate::as_string)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("loker.id: missing id"))?;
    let eligibility = eligibility(&item);
    let pay = pay(&item);
    let description_md = description(&item)?;
    let posted_at = posted_at(&item);
    let seniority = item
        .level
        .as_ref()
        .and_then(|l| l.name.as_deref())
        .and_then(seniority);
    let category = crate::categories(item.categories.iter().flat_map(|c| {
        c.parent
            .iter()
            .filter_map(|p| p.name.as_deref())
            .chain(c.name.as_deref())
    }))
    .or_else(|| {
        item.category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    let employment_type = item
        .types
        .first()
        .and_then(|t| t.name.as_deref())
        .filter(|s| !s.trim().is_empty())
        .or(item.job_type.as_deref())
        .and_then(employment_type);
    let tech_tags = item
        .job_skills
        .iter()
        .filter_map(|s| s.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    let company = item
        .company_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.company
                .and_then(|c| c.name)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| anyhow::anyhow!("loker.id: missing company_name"))?;
    Ok(NewJob {
        source_id: SOURCE_ID.into(),
        source_job_id: id,
        source_url: page_url.clone(),
        canonical_url: page_url.clone(),
        apply_url: Some(page_url),
        title: item.title,
        company,
        company_logo: None,
        seniority,
        category,
        employment_type,
        eligibility,
        pay,
        tech_tags,
        description_md,
        posted_at,
        expires_at: None,
        visa: None,
        experience: None,
        raw,
    })
}
