use chrono::DateTime;
use loker_core::model::{Eligibility, NewJob, Pay, PayExtra, PayExtraKind, Workplace};
use loker_core::normalize::{self, eligibility_from_text, employment_type};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

use crate::{HttpClient, get_text, html_to_md};

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    jobs: Option<Vec<Box<RawValue>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    is_listed: Option<bool>,
}

pub(crate) async fn fetch_raw(
    client: &HttpClient,
    board: &str,
) -> anyhow::Result<Vec<Box<RawValue>>> {
    use anyhow::Context;
    let url = crate::url(
        "https://api.ashbyhq.com",
        &format!(
            "/posting-api/job-board/{}?includeCompensation=true",
            crate::segment(board)
        ),
    );
    let body = get_text(client, &url).await?;
    let env: Envelope =
        serde_json::from_str(&body).with_context(|| format!("GET {url}: not JSON"))?;
    Ok(env
        .jobs
        .unwrap_or_default()
        .into_iter()
        .filter(|j| {
            serde_json::from_str::<Listed>(j.get())
                .ok()
                .and_then(|l| l.is_listed)
                != Some(false)
        })
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    title: String,
    location: Option<String>,
    address: Option<Address>,
    #[serde(default)]
    secondary_locations: Vec<Secondary>,
    is_remote: Option<bool>,
    workplace_type: Option<String>,
    job_url: String,
    apply_url: Option<String>,
    published_at: Option<String>,
    description_html: Option<String>,
    employment_type: Option<String>,
    compensation: Option<Compensation>,
    department: Option<String>,
    team: Option<String>,
}

#[derive(Deserialize)]
struct Secondary {
    location: Option<String>,
    address: Option<Address>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Address {
    postal_address: Option<PostalAddress>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostalAddress {
    address_locality: Option<String>,
    address_region: Option<String>,
    address_country: Option<String>,
}

pub(crate) struct PostalPlaces {
    pub countries: Vec<String>,
    pub regions: Vec<String>,
    pub labels: Vec<String>,
    pub city_only: bool,
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

fn postal_places(addr: &PostalAddress) -> Option<PostalPlaces> {
    let country = non_empty(addr.address_country.as_deref());
    let region = non_empty(addr.address_region.as_deref());
    let locality = non_empty(addr.address_locality.as_deref());
    let mut countries = Vec::new();
    let mut regions = Vec::new();
    let mut labels = Vec::new();
    for field in [country, region, locality].into_iter().flatten() {
        let parsed = eligibility_from_text(field, Some(true));
        if parsed.names_places() {
            countries.extend(parsed.countries);
            regions.extend(parsed.regions);
            labels.push(field.to_string());
            break;
        }
    }
    if countries.is_empty() && regions.is_empty() {
        return None;
    }
    let city_only = locality.is_some_and(|loc| {
        !loc.eq_ignore_ascii_case("remote") && !country.is_some_and(|c| loc.eq_ignore_ascii_case(c))
    });
    Some(PostalPlaces {
        countries,
        regions,
        labels,
        city_only,
    })
}

fn names_a_place(location: &str) -> bool {
    location.split(|c: char| !c.is_alphanumeric()).any(|w| {
        !w.is_empty()
            && !matches!(
                w.to_ascii_lowercase().as_str(),
                "remote" | "hq" | "anywhere" | "any" | "location" | "worldwide" | "global"
            )
    })
}

pub(crate) fn fallback_postal_places(raw: &Value) -> Option<PostalPlaces> {
    let item: Item = serde_json::from_value(raw.clone()).ok()?;
    let mut countries = Vec::new();
    let mut regions = Vec::new();
    let mut labels = Vec::new();
    let mut city_only = true;
    for addr in item
        .address
        .as_ref()
        .into_iter()
        .chain(
            item.secondary_locations
                .iter()
                .filter_map(|s| s.address.as_ref()),
        )
        .filter_map(|a| a.postal_address.as_ref())
    {
        if let Some(found) = postal_places(addr) {
            countries.extend(found.countries);
            regions.extend(found.regions);
            labels.extend(found.labels);
            if !found.city_only {
                city_only = false;
            }
        }
    }
    countries.sort();
    countries.dedup();
    regions.sort();
    regions.dedup();
    labels.sort();
    labels.dedup();
    if countries.is_empty() && regions.is_empty() {
        return None;
    }
    Some(PostalPlaces {
        countries,
        regions,
        labels,
        city_only,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Compensation {
    compensation_tier_summary: Option<String>,
    #[serde(default)]
    compensation_tiers: Vec<Tier>,
}

#[derive(Deserialize)]
struct Tier {
    title: Option<String>,
    #[serde(default)]
    components: Vec<Component>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Component {
    compensation_type: String,
    currency_code: Option<String>,
    interval: Option<String>,
    min_value: Option<f64>,
    max_value: Option<f64>,
}

fn pay(c: Compensation) -> Option<Pay> {
    let several = c.compensation_tiers.len() > 1;
    let (mut base, mut extras) = (Vec::new(), Vec::new());
    for tier in &c.compensation_tiers {
        for x in &tier.components {
            let period = x.interval.as_deref().and_then(normalize::pay_period);
            let money =
                || normalize::money(x.min_value, x.max_value, x.currency_code.as_deref(), period);
            let (kind, amount, percent) = match x.compensation_type.as_str() {
                "Salary" => {
                    if let Some(mut m) = money() {
                        m.label = tier.title.clone().filter(|_| several);
                        base.push(m);
                    }
                    continue;
                }
                "EquityPercentage" => (
                    PayExtraKind::Equity,
                    None,
                    normalize::percent(x.min_value, x.max_value),
                ),
                "EquityCashValue" => (PayExtraKind::Equity, money(), None),
                "Bonus" => (PayExtraKind::Bonus, money(), None),
                "Commission" => (PayExtraKind::Commission, money(), None),
                _ => continue,
            };
            extras.push(PayExtra {
                kind,
                amount,
                percent,
            });
        }
    }
    normalize::pay_from(base, extras, c.compensation_tier_summary.as_deref())
}

pub fn transform(source_id: &str, board: &str, raw: Value) -> anyhow::Result<NewJob> {
    let item: Item = serde_json::from_value(raw.clone())?;
    let mut locations: Vec<String> = item.location.iter().cloned().collect();
    locations.extend(
        item.secondary_locations
            .iter()
            .filter_map(|s| s.location.clone()),
    );
    let text = locations.join("; ");
    let mut eligibility = match item.workplace_type.as_deref() {
        Some("Remote") => eligibility_from_text(&text, Some(true)),
        Some("OnSite") => eligibility_from_text(&text, Some(false)),
        Some("Hybrid") => Eligibility {
            workplace: Workplace::Hybrid,
            ..eligibility_from_text(&text, Some(false))
        },
        _ => eligibility_from_text(&text, item.is_remote),
    };
    let explicit_remote = item.workplace_type.as_deref() == Some("Remote")
        || (item.workplace_type.is_none() && item.is_remote == Some(true))
        || eligibility.workplace == Workplace::Remote;
    let had_places = eligibility.names_places();
    let mut added_labels = Vec::new();
    let mut added_city_only = true;
    let mut added_any = false;
    let entries = std::iter::once((item.location.as_deref(), item.address.as_ref())).chain(
        item.secondary_locations
            .iter()
            .map(|s| (s.location.as_deref(), s.address.as_ref())),
    );
    for (loc, addr) in entries {
        let Some(postal) = addr.and_then(|a| a.postal_address.as_ref()) else {
            continue;
        };
        let loc_text = loc.unwrap_or("").trim();
        let parsed = eligibility_from_text(loc_text, None);
        if parsed.names_places() || parsed.elsewhere == loker_core::model::Elsewhere::Open {
            continue;
        }
        if explicit_remote && !names_a_place(loc_text) {
            continue;
        }
        if let Some(found) = postal_places(postal) {
            eligibility.countries.extend(found.countries);
            eligibility.regions.extend(found.regions);
            added_labels.extend(found.labels);
            if !found.city_only {
                added_city_only = false;
            }
            added_any = true;
        }
    }
    if added_any {
        eligibility.countries.sort();
        eligibility.countries.dedup();
        eligibility.regions.sort();
        eligibility.regions.dedup();
        added_labels.sort();
        added_labels.dedup();
        if !had_places {
            let label = added_labels.join(", ");
            if explicit_remote && added_city_only {
                eligibility.workplace = Workplace::Unknown;
                eligibility.confidence = 0.5;
                eligibility.evidence = Some(format!(
                    "Ashby postalAddress names a city in {label}, not where remote work may be done from"
                ));
            } else if explicit_remote {
                eligibility.workplace = Workplace::Remote;
                eligibility.confidence = 0.6;
                eligibility.evidence = Some(format!("Ashby postalAddress: {label}"));
            } else if eligibility.workplace == Workplace::Unknown {
                eligibility.confidence = 0.5;
                eligibility.evidence = Some(format!("Ashby postalAddress: {label}"));
            }
        }
    }
    let canonical = item.job_url;
    Ok(NewJob {
        source_id: source_id.into(),
        source_job_id: item.id,
        source_url: canonical.clone(),
        canonical_url: canonical,
        apply_url: item.apply_url,
        title: item.title,
        company: board.to_string(),
        company_logo: None,
        seniority: None,
        category: crate::categories(
            [item.department.as_deref(), item.team.as_deref()]
                .into_iter()
                .flatten(),
        ),
        employment_type: item.employment_type.as_deref().map(employment_type),
        eligibility,
        pay: item.compensation.and_then(pay),
        tech_tags: Vec::new(),
        description_md: html_to_md(item.description_html.as_deref())?,
        posted_at: item
            .published_at
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.to_utc()),
        expires_at: None,
        visa: None,
        experience: None,
        raw,
    })
}
