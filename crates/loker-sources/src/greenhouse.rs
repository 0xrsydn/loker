use chrono::DateTime;
use loker_core::model::{Eligibility, Elsewhere, NewJob, Workplace};
use loker_core::normalize::{decode_entities, eligibility_from_text};
use serde::Deserialize;
use serde_json::Value;

use crate::{HttpClient, get_json, html_to_md};

pub async fn fetch(client: &HttpClient, board: &str) -> anyhow::Result<Vec<Value>> {
    let url = crate::url(
        "https://boards-api.greenhouse.io",
        &format!("/v1/boards/{}/jobs?content=true", crate::segment(board)),
    );
    let body = get_json(client, &url).await?;
    Ok(body
        .get("jobs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

#[derive(Deserialize)]
struct Item {
    id: u64,
    title: String,
    absolute_url: Option<String>,
    location: Option<Location>,
    #[serde(default)]
    offices: Option<Vec<Office>>,
    #[serde(default)]
    metadata: Option<Vec<Metadata>>,
    company_name: Option<String>,
    first_published: Option<String>,
    updated_at: Option<String>,
    content: Option<String>,
    #[serde(default)]
    departments: Vec<Location>,
}

#[derive(Deserialize)]
struct Location {
    name: Option<String>,
}

#[derive(Deserialize)]
struct Office {
    name: Option<String>,
    location: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    name: Option<String>,
    value: Option<Value>,
}

const WORK_MODE_FIELDS: [&str; 8] = [
    "workplace type",
    "location type",
    "workplace",
    "work model",
    "work arrangement",
    "remote?",
    "remote eligible",
    "home based?",
];

const LOCATION_FIELDS: [&str; 7] = [
    "job posting location",
    "job location",
    "careers page: location",
    "job posting locations/entities",
    "target remote countries / states locations [for job wrapping]",
    "country",
    "country [wd]",
];

fn meta_strings(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => {
            let s = s.trim();
            (!s.is_empty()).then(|| s.to_string()).into_iter().collect()
        }
        Value::Array(arr) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        Value::Bool(true) => vec!["yes".into()],
        Value::Bool(false) => vec!["no".into()],
        _ => Vec::new(),
    }
}

fn work_mode(meta: &[Metadata]) -> Option<Workplace> {
    meta.iter().find_map(|m| {
        let label = m.name.as_deref()?.trim().to_ascii_lowercase();
        if !WORK_MODE_FIELDS.contains(&label.as_str()) {
            return None;
        }
        let values = meta_strings(m.value.as_ref()?);
        let value = values.first()?.to_ascii_lowercase();
        let yes_no = matches!(
            label.as_str(),
            "remote?" | "remote eligible" | "home based?"
        );
        if value.starts_with("hybrid") {
            Some(Workplace::Hybrid)
        } else if value.starts_with("remote")
            || value.starts_with("distributed")
            || value.starts_with("home based")
            || value.starts_with("home-based")
            || (yes_no && value == "yes")
        {
            Some(Workplace::Remote)
        } else if [
            "on-site",
            "onsite",
            "on site",
            "in-office",
            "in office",
            "office",
        ]
        .iter()
        .any(|w| value.starts_with(w))
            || (yes_no && value == "no")
        {
            Some(Workplace::Onsite)
        } else {
            None
        }
    })
}

fn office_text(o: &Office) -> Option<&str> {
    o.location
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| o.name.as_deref().map(str::trim).filter(|s| !s.is_empty()))
}

fn office_is_remote(o: &Office) -> bool {
    [o.name.as_deref(), o.location.as_deref()]
        .into_iter()
        .flatten()
        .any(|s| s.to_ascii_lowercase().contains("remote"))
}

fn remote_hint(workplace: Workplace) -> Option<bool> {
    match workplace {
        Workplace::Remote => Some(true),
        Workplace::Onsite | Workplace::Hybrid => Some(false),
        Workplace::Unknown => None,
    }
}

fn apply_fallback(target: &mut Eligibility, parsed: Eligibility, label: String) {
    target.countries = parsed.countries;
    target.regions = parsed.regions;
    target.elsewhere = parsed.elsewhere;
    match target.workplace {
        Workplace::Onsite | Workplace::Hybrid => {
            if target.onsite_city.is_none() {
                target.onsite_city = parsed.onsite_city;
            }
        }
        Workplace::Remote | Workplace::Unknown => {
            target.workplace = parsed.workplace;
            if target.onsite_city.is_none() {
                target.onsite_city = parsed.onsite_city;
            }
        }
    }
    target.confidence = parsed.confidence;
    target.evidence = Some(label.chars().take(240).collect());
}

pub(crate) struct OfficePlaces {
    pub countries: Vec<String>,
    pub regions: Vec<String>,
    pub text: String,
}

pub(crate) fn fallback_office_places(raw: &Value) -> Option<OfficePlaces> {
    let item: Item = serde_json::from_value(raw.clone()).ok()?;
    let offices = item.offices.as_deref().unwrap_or(&[]);
    let mut parts: Vec<&str> = offices.iter().filter_map(office_text).collect();
    parts.dedup();
    if parts.is_empty() {
        return None;
    }
    let text = parts.join("; ");
    let parsed = eligibility_from_text(&text, Some(true));
    if !parsed.names_places() {
        return None;
    }
    Some(OfficePlaces {
        countries: parsed.countries,
        regions: parsed.regions,
        text,
    })
}

fn eligibility(item: &Item) -> Eligibility {
    let location = item
        .location
        .as_ref()
        .and_then(|l| l.name.as_deref())
        .unwrap_or("")
        .trim();
    let metadata = item.metadata.as_deref().unwrap_or(&[]);
    let all_offices = item.offices.as_deref().unwrap_or(&[]);
    let mut e = eligibility_from_text(location, None);
    if e.workplace == Workplace::Unknown
        && let Some(mode) = work_mode(metadata)
    {
        e = match mode {
            Workplace::Remote => eligibility_from_text(location, Some(true)),
            Workplace::Onsite => eligibility_from_text(location, Some(false)),
            Workplace::Hybrid => Eligibility {
                workplace: Workplace::Hybrid,
                ..eligibility_from_text(location, Some(false))
            },
            Workplace::Unknown => e,
        };
    }
    if e.names_places() || e.elsewhere == Elsewhere::Open {
        return e;
    }
    let hint = remote_hint(e.workplace);
    for wanted in LOCATION_FIELDS {
        for m in metadata {
            let Some(name) = m.name.as_deref().map(str::trim) else {
                continue;
            };
            if !name.eq_ignore_ascii_case(wanted) {
                continue;
            }
            let Some(val) = m.value.as_ref() else {
                continue;
            };
            let values = meta_strings(val);
            if values.is_empty() {
                continue;
            }
            let text = values.join("; ");
            let parsed = eligibility_from_text(&text, hint);
            if parsed.names_places() || parsed.elsewhere == Elsewhere::Open {
                apply_fallback(&mut e, parsed, format!("Greenhouse {name}: {text}"));
                return e;
            }
        }
    }
    let offices: Vec<&str> = if e.workplace == Workplace::Remote {
        all_offices
            .iter()
            .filter(|o| office_is_remote(o))
            .filter_map(office_text)
            .collect()
    } else {
        all_offices.iter().filter_map(office_text).collect()
    };
    let mut deduped = Vec::new();
    for o in offices {
        if !deduped.contains(&o) {
            deduped.push(o);
        }
    }
    if !deduped.is_empty() {
        let text = deduped.join("; ");
        let parsed = eligibility_from_text(&text, hint);
        if parsed.names_places() || parsed.elsewhere == Elsewhere::Open {
            apply_fallback(&mut e, parsed, format!("Greenhouse offices: {text}"));
        }
    }
    e
}

pub fn transform(source_id: &str, board: &str, raw: Value) -> anyhow::Result<NewJob> {
    let item: Item = serde_json::from_value(raw.clone())?;
    let board = board.to_lowercase();
    let canonical = format!("https://job-boards.greenhouse.io/{board}/jobs/{}", item.id);
    let eligibility = eligibility(&item);
    let posted = item.first_published.or(item.updated_at);
    let content = item.content.as_deref().map(decode_entities);
    Ok(NewJob {
        source_id: source_id.into(),
        source_job_id: item.id.to_string(),
        source_url: item
            .absolute_url
            .clone()
            .unwrap_or_else(|| canonical.clone()),
        canonical_url: canonical,
        apply_url: item.absolute_url,
        title: item.title,
        company: item.company_name.unwrap_or(board),
        seniority: None,
        category: crate::categories(item.departments.iter().filter_map(|d| d.name.as_deref())),
        employment_type: None,
        eligibility,
        pay: None,
        tech_tags: Vec::new(),
        description_md: html_to_md(content.as_deref())?,
        posted_at: posted
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.to_utc()),
        expires_at: None,
        visa: None,
        experience: None,
        raw,
    })
}
