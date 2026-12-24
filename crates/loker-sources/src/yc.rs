use std::collections::BTreeSet;
use std::time::Duration;

use chrono::{DateTime, Utc};
use loker_core::model::{
    Eligibility, Elsewhere, Method, Money, NewJob, Pay, PayExtra, PayExtraKind, Period,
    Sponsorship, Visa, Workplace,
};
use loker_core::normalize::{self, Place, employment_type};
use loker_core::{country, experience_text};
use serde_json::{Map, Value};

use crate::{HttpClient, as_string, get_text};

pub const SOURCE_ID: &str = "ycombinator";

const HOST: &str = "https://www.ycombinator.com";
const SITEMAP: &str = "/jobs/sitemap.xml";

const COMPANIES_PER_PAGE: usize = 40;
const PAUSE: Duration = Duration::from_secs(1);

pub async fn fetch(client: &HttpClient, pages: u32) -> anyhow::Result<Vec<Value>> {
    let xml = get_text(client, &crate::url(HOST, SITEMAP)).await?;
    let slugs = company_slugs(&xml)?;
    if slugs.is_empty() {
        anyhow::bail!("the sitemap lists no job pages");
    }
    let take = (pages.clamp(1, 50) as usize)
        .saturating_mul(COMPANIES_PER_PAGE)
        .min(slugs.len());
    let start = if take == slugs.len() {
        0
    } else {
        (Utc::now().timestamp() as usize / 86_400).wrapping_mul(take) % slugs.len()
    };
    let mut items = Vec::new();
    for i in 0..take {
        let slug = &slugs[(start + i) % slugs.len()];
        if i > 0 {
            tokio::time::sleep(PAUSE).await;
        }
        match get_page(
            client,
            &crate::url(HOST, &format!("/companies/{slug}/jobs")),
        )
        .await
        {
            Ok(body) => items.extend(page_jobs(&body, slug).unwrap_or_default()),
            Err(e) => tracing::warn!(%slug, "skipping a company page: {e:#}"),
        }
    }
    Ok(items)
}

async fn get_page(client: &HttpClient, url: &str) -> anyhow::Result<String> {
    let mut pause = Duration::from_secs(20);
    for attempt in 1..=3 {
        let resp = client.get(url).send().await?;
        if resp.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Ok(resp.error_for_status()?.text().await?);
        }
        if attempt == 3 {
            anyhow::bail!("GET {url}: rate limited three times");
        }
        tracing::warn!(%url, attempt, "rate limited, waiting {pause:?}");
        tokio::time::sleep(pause).await;
        pause *= 2;
    }
    unreachable!()
}

fn company_slugs(xml: &str) -> anyhow::Result<Vec<String>> {
    let doc = roxmltree::Document::parse(xml)?;
    let mut slugs = BTreeSet::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("loc")) {
        let Some(path) = node.text().map(str::trim) else {
            continue;
        };
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        if let [
            "https:",
            "",
            "www.ycombinator.com",
            "companies",
            slug,
            "jobs",
            _,
        ] = parts.as_slice()
        {
            slugs.insert((*slug).to_string());
        }
    }
    Ok(slugs.into_iter().collect())
}

fn page_jobs(html: &str, slug: &str) -> anyhow::Result<Vec<Value>> {
    let raw = data_page(html).ok_or_else(|| anyhow::anyhow!("{slug}: no data-page"))?;
    let page: Value = serde_json::from_str(&raw)?;
    let props = page
        .get("props")
        .ok_or_else(|| anyhow::anyhow!("{slug}: data-page has no props"))?;
    let postings = props
        .get("jobPostings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let company = props.get("company").cloned().unwrap_or(Value::Null);
    let company = Map::from_iter([
        ("slug".to_string(), Value::from(slug)),
        (
            "name".to_string(),
            company.get("name").cloned().unwrap_or(Value::Null),
        ),
        (
            "batch".to_string(),
            company.get("batch_name").cloned().unwrap_or(Value::Null),
        ),
        (
            "small_logo_url".to_string(),
            company
                .get("small_logo_url")
                .cloned()
                .unwrap_or(Value::Null),
        ),
    ]);
    Ok(postings
        .into_iter()
        .map(|job| {
            Value::Object(Map::from_iter([
                ("job".to_string(), job),
                ("company".to_string(), Value::Object(company.clone())),
            ]))
        })
        .collect())
}

fn data_page(html: &str) -> Option<String> {
    let start = html.find("data-page=\"")? + "data-page=\"".len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    Some(
        rest[..end]
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

pub fn transform(raw: Value) -> anyhow::Result<NewJob> {
    let job = raw
        .get("job")
        .ok_or_else(|| anyhow::anyhow!("missing job"))?;
    let s = |k: &str| job.get(k).and_then(as_string).filter(|v| !v.is_empty());
    let id = s("id").ok_or_else(|| anyhow::anyhow!("missing id"))?;
    let title = s("title").ok_or_else(|| anyhow::anyhow!("missing title"))?;
    let company = s("companyName")
        .or_else(|| {
            raw.get("company")
                .and_then(|c| c.get("name"))
                .and_then(as_string)
        })
        .ok_or_else(|| anyhow::anyhow!("missing company"))?;
    let path = s("url").ok_or_else(|| anyhow::anyhow!("missing url"))?;
    let link = format!("{HOST}{path}");
    let location = s("location").unwrap_or_default();
    Ok(NewJob {
        source_id: SOURCE_ID.into(),
        source_job_id: id,
        source_url: link.clone(),
        canonical_url: link.clone(),
        apply_url: Some(link),
        title,
        company,
        company_logo: raw
            .pointer("/company/small_logo_url")
            .and_then(Value::as_str)
            .map(str::to_owned),
        seniority: None,
        category: crate::categories(
            [s("prettyRole"), s("roleSpecificType")]
                .into_iter()
                .flatten(),
        ),
        employment_type: s("type").as_deref().map(employment_type),
        eligibility: eligibility(&location),
        pay: pay_of(job),
        tech_tags: job
            .get("skills")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(as_string)
                    .map(|t| t.trim().to_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        description_md: None,
        posted_at: s("createdAt").and_then(|t| age(&t)),
        expires_at: None,
        visa: visa_of(job),
        experience: s("minExperience")
            .as_deref()
            .and_then(experience_text::experience_from_field),
        raw,
    })
}

fn eligibility(location: &str) -> Eligibility {
    let raw = location.trim();
    let mut offices: Vec<String> = Vec::new();
    let mut remote_countries: Vec<String> = Vec::new();
    let mut remote_cities: Vec<String> = Vec::new();
    let mut bare_remote = false;
    let mut first_office: Option<String> = None;
    for option in raw.split(" / ").map(str::trim).filter(|o| !o.is_empty()) {
        if let Some(inside) = option
            .strip_prefix("Remote (")
            .and_then(|r| r.strip_suffix(')'))
        {
            for item in inside.split(';').map(str::trim) {
                match (item.contains(','), place_country(item)) {
                    (false, Some(c)) => remote_countries.push(c),
                    (true, Some(c)) => remote_cities.push(c),
                    _ => {}
                }
            }
        } else if option.eq_ignore_ascii_case("remote") {
            bare_remote = true;
        } else {
            first_office.get_or_insert_with(|| option.to_string());
            if let Some(c) = place_country(option) {
                offices.push(c);
            }
        }
    }
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v.dedup();
        v
    };
    let base = Eligibility {
        raw: (!raw.is_empty()).then(|| raw.to_string()),
        confidence: 0.9,
        method: Method::Source,
        ..Eligibility::unknown(Method::Source)
    };
    if !remote_countries.is_empty() {
        Eligibility {
            workplace: Workplace::Remote,
            countries: sorted(remote_countries),
            ..base
        }
    } else if !remote_cities.is_empty() {
        Eligibility {
            countries: sorted(remote_cities),
            evidence: Some("remote near the listed cities".into()),
            ..base
        }
    } else if bare_remote {
        Eligibility {
            workplace: Workplace::Remote,
            elsewhere: Elsewhere::NotStated,
            countries: sorted(offices),
            evidence: Some("\"Remote\" without saying where".into()),
            ..base
        }
    } else if let Some(office) = first_office {
        Eligibility {
            workplace: Workplace::Onsite,
            onsite_city: Some(office),
            countries: sorted(offices),
            ..base
        }
    } else {
        base
    }
}

fn place_country(option: &str) -> Option<String> {
    let option = option.trim_end_matches(" - In Office").trim();
    let parts: Vec<&str> = option.split(',').map(str::trim).collect();
    let last = *parts.last()?;
    if last.len() == 2 && last.chars().all(|c| c.is_ascii_uppercase()) {
        if let Some(c) = country::to_alpha2(last) {
            return Some(c.to_string());
        }
        if parts.len() >= 2
            && let Some(c) = country::code_after_place(last, None)
        {
            return Some(c.to_string());
        }
    }
    if let Some(c) = parts
        .iter()
        .rev()
        .find_map(|p| match normalize::place(&p.to_lowercase()) {
            Some(Place::Country(c) | Place::Subdivision(c) | Place::City(c)) => Some(c.to_string()),
            _ => None,
        })
    {
        return Some(c);
    }
    let parsed = normalize::eligibility_from_text(option, None);
    (parsed.countries.len() == 1).then(|| parsed.countries[0].clone())
}

fn visa_of(job: &Value) -> Option<Visa> {
    let text = job.get("visa").and_then(as_string)?;
    let sponsorship = match text.trim() {
        "Will sponsor" => Sponsorship::Offered,
        "US citizen/visa only" => Sponsorship::NotOffered,
        _ => return None,
    };
    Some(Visa {
        sponsorship,
        evidence: format!("visa: {text}"),
    })
}

fn pay_of(job: &Value) -> Option<Pay> {
    let text = job
        .get("salaryRange")
        .and_then(as_string)
        .unwrap_or_default();
    let text = text.trim();
    let base: Vec<Money> = if text.is_empty() {
        Vec::new()
    } else {
        parse_money(text).into_iter().collect()
    };
    let extras = job
        .get("equityRange")
        .and_then(as_string)
        .and_then(|t| {
            let (min, max) = amounts(&t)?;
            normalize::percent(min, max).map(|percent| PayExtra {
                kind: PayExtraKind::Equity,
                amount: None,
                percent: Some(percent),
            })
        })
        .into_iter()
        .collect();
    normalize::pay_from(base, extras, (!text.is_empty()).then_some(text))
}

fn parse_money(text: &str) -> Option<Money> {
    let (min, max) = amounts(text)?;
    let currency = currency(text)?;
    let period = if text.to_lowercase().contains("month") {
        Period::Month
    } else {
        Period::Year
    };
    normalize::money(min, max, Some(&currency), Some(period))
}

fn amounts(text: &str) -> Option<(Option<f64>, Option<f64>)> {
    let mut found: Vec<f64> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == ',') {
            i += 1;
        }
        let digits: String = chars[start..i].iter().filter(|c| **c != ',').collect();
        let Ok(mut v) = digits.parse::<f64>() else {
            continue;
        };
        let mut j = i;
        while j < chars.len() && chars[j] == ' ' {
            j += 1;
        }
        if let Some(&c) = chars.get(j) {
            let scale = match c.to_ascii_uppercase() {
                'K' => Some(1_000.0),
                'M' => Some(1_000_000.0),
                'B' => Some(1_000_000_000.0),
                _ => None,
            };
            if let Some(scale) = scale {
                v *= scale;
                i = j + 1;
            }
        }
        found.push(v);
        if found.len() == 2 {
            break;
        }
    }
    match found.as_slice() {
        [] => None,
        [one] => Some((Some(*one), Some(*one))),
        [a, b] => Some((Some(*a), Some(*b))),
        _ => None,
    }
}

fn currency(text: &str) -> Option<String> {
    let code = text
        .split_whitespace()
        .rfind(|w| w.len() == 3 && w.chars().all(|c| c.is_ascii_uppercase()));
    if let Some(code) = code {
        return Some(code.to_string());
    }
    let symbol = text
        .chars()
        .find(|c| matches!(c, '$' | '€' | '£' | '₹' | '¥'))?;
    Some(
        match symbol {
            '$' => "USD",
            '€' => "EUR",
            '£' => "GBP",
            '₹' => "INR",
            '¥' => "JPY",
            _ => return None,
        }
        .to_string(),
    )
}

fn age(text: &str) -> Option<DateTime<Utc>> {
    let lower = text.to_lowercase();
    let n: f64 = lower
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| !w.is_empty())
        .and_then(|w| w.parse().ok())?;
    let unit = if lower.contains("minute") {
        60.0
    } else if lower.contains("hour") {
        3_600.0
    } else if lower.contains("day") {
        86_400.0
    } else if lower.contains("week") {
        604_800.0
    } else if lower.contains("month") {
        2_592_000.0
    } else if lower.contains("year") {
        31_536_000.0
    } else {
        return None;
    };
    chrono::TimeDelta::try_seconds((n * unit) as i64)
        .and_then(|ago| Utc::now().checked_sub_signed(ago))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(extra: Value) -> Value {
        let mut base = json!({
            "id": 119313,
            "title": "Founding Research Engineer",
            "url": "/companies/mederva/jobs/243nIzK-founding-research-engineer",
            "companyName": "Mederva",
            "location": "San Francisco, CA, US / Remote (US)",
            "type": "Full-time",
            "prettyRole": "Engineering",
            "roleSpecificType": "Machine learning",
            "visa": "US citizen/visa only",
            "skills": ["Python", "Machine Learning"],
            "createdAt": "23 days",
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({ "job": base, "company": { "slug": "mederva", "name": "Mederva" } })
    }

    #[test]
    fn an_age_too_old_to_date_is_no_date() {
        let ago = |text: &str| age(text).map(|t| (Utc::now() - t).num_days());
        assert_eq!(ago("23 days"), Some(23));
        assert_eq!(ago("over 1 year"), Some(365));
        assert_eq!(ago("over 300000000 years"), None);
        assert_eq!(ago(&format!("{} years", "9".repeat(400))), None);
    }

    #[test]
    fn money_reads_the_boards_shapes() {
        let cases = [
            (
                "$250K - $285K",
                Some((250_000.0, 285_000.0, "USD", Period::Year)),
            ),
            ("$60K", Some((60_000.0, 60_000.0, "USD", Period::Year))),
            (
                "15K-20K INR / monthly",
                Some((15_000.0, 20_000.0, "INR", Period::Month)),
            ),
            (
                "50K-95K EUR",
                Some((50_000.0, 95_000.0, "EUR", Period::Year)),
            ),
            (
                "$100K - $150K CAD",
                Some((100_000.0, 150_000.0, "CAD", Period::Year)),
            ),
            (
                "2M-5M INR",
                Some((2_000_000.0, 5_000_000.0, "INR", Period::Year)),
            ),
            ("Competitive", None),
            ("", None),
        ];
        for (text, want) in cases {
            let got = parse_money(text);
            match want {
                None => assert!(got.is_none(), "{text}: expected nothing, got {got:?}"),
                Some((min, max, currency, period)) => {
                    let got = got.unwrap_or_else(|| panic!("{text}: expected pay"));
                    assert_eq!(
                        (got.min, got.max, got.currency.as_str(), got.period),
                        (Some(min), Some(max), currency, Some(period)),
                        "{text}"
                    );
                }
            }
        }
    }

    #[test]
    fn pay_drops_what_cannot_be_a_salary() {
        for text in ["$1", "$220 - $285", "$0"] {
            let j = job(json!({ "salaryRange": text }));
            assert!(
                pay_of(&j["job"]).is_none(),
                "{text} should not be pay: {:?}",
                pay_of(&j["job"])
            );
        }
    }

    #[test]
    fn visa_is_the_boards_own_field() {
        let offered = visa_of(&job(json!({ "visa": "Will sponsor" }))["job"]).expect("offered");
        assert_eq!(offered.sponsorship, Sponsorship::Offered);
        let closed =
            visa_of(&job(json!({ "visa": "US citizen/visa only" }))["job"]).expect("closed");
        assert_eq!(closed.sponsorship, Sponsorship::NotOffered);
        assert!(
            visa_of(&job(json!({ "visa": "US citizenship/visa not required" }))["job"]).is_none()
        );
    }

    #[test]
    fn transform_keeps_the_fields_the_board_states() {
        let j = transform(job(
            json!({ "salaryRange": "$250K - $285K", "equityRange": "0.50% - 1.00%" }),
        ))
        .expect("transform");
        assert_eq!(j.source_job_id, "119313");
        assert_eq!(j.company, "Mederva");
        assert_eq!(
            j.canonical_url,
            "https://www.ycombinator.com/companies/mederva/jobs/243nIzK-founding-research-engineer"
        );
        assert_eq!(j.employment_type.as_deref(), Some("full_time"));
        assert_eq!(j.category.as_deref(), Some("Engineering; Machine learning"));
        assert_eq!(j.tech_tags, ["python", "machine learning"]);
        assert_eq!(
            j.eligibility.raw.as_deref(),
            Some("San Francisco, CA, US / Remote (US)")
        );
        let pay = j.pay.expect("pay");
        assert_eq!(pay.usd_month_max, Some(23_750));
        assert_eq!(pay.extras.len(), 1);
        assert!(j.posted_at.is_some());
    }

    #[test]
    fn location_reads_the_boards_grammar() {
        use Workplace::*;
        let cases: &[(&str, Workplace, Elsewhere, &[&str])] = &[
            (
                "San Francisco, CA, US / Remote (US)",
                Remote,
                Elsewhere::Excluded,
                &["US"],
            ),
            (
                "Remote (US; CA; MX)",
                Remote,
                Elsewhere::Excluded,
                &["CA", "MX", "US"],
            ),
            (
                "US / CA / MX / Remote (US; CA; MX)",
                Remote,
                Elsewhere::Excluded,
                &["CA", "MX", "US"],
            ),
            (
                "San Francisco, CA, US / Remote (San Francisco, CA, US)",
                Unknown,
                Elsewhere::Excluded,
                &["US"],
            ),
            (
                "Berlin, BE, DE / Berlin, Berlin, DE / San Francisco, CA, US / New York, NY, US / TW / Remote",
                Remote,
                Elsewhere::NotStated,
                &["DE", "TW", "US"],
            ),
            ("Remote", Remote, Elsewhere::NotStated, &[]),
            (
                "Munich, BY, DE / Munich, Bavaria, DE",
                Onsite,
                Elsewhere::Excluded,
                &["DE"],
            ),
            (
                "San Francisco - In Office",
                Onsite,
                Elsewhere::Excluded,
                &["US"],
            ),
            ("New York, NY, US", Onsite, Elsewhere::Excluded, &["US"]),
            ("New York City, NY", Onsite, Elsewhere::Excluded, &["US"]),
            ("Lehi, UT", Onsite, Elsewhere::Excluded, &["US"]),
            ("Warsaw Office", Onsite, Elsewhere::Excluded, &["PL"]),
            ("Noida, Uttar Pradesh", Onsite, Elsewhere::Excluded, &["IN"]),
            ("Munich, Germany", Onsite, Elsewhere::Excluded, &["DE"]),
            (
                "Austin, TX, US / Chih., MX / Chihuahua, MX",
                Onsite,
                Elsewhere::Excluded,
                &["MX", "US"],
            ),
        ];
        for &(text, workplace, elsewhere, countries) in cases {
            let e = eligibility(text);
            assert_eq!(
                (
                    e.workplace,
                    e.elsewhere,
                    e.countries
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .as_slice()
                ),
                (workplace, elsewhere, countries),
                "{text}"
            );
        }
        assert_eq!(
            eligibility("San Francisco, CA, US").onsite_city.as_deref(),
            Some("San Francisco, CA, US")
        );
    }

    #[test]
    fn a_company_page_gives_its_jobs_the_small_logo() {
        let small = "https://bookface-images.s3.amazonaws.com/small_logos/3e9a.png";
        let page = json!({ "props": {
            "company": {
                "name": "Mederva", "batch_name": "W25", "small_logo_url": small,
                "logo_url": "https://bookface-images.s3.us-west-2.amazonaws.com/logos/0d17.png?X-Amz-Signature=x"
            },
            "jobPostings": [job(json!({}))["job"]],
        }});
        let html = format!(
            "<div data-page=\"{}\"></div>",
            page.to_string()
                .replace('&', "&amp;")
                .replace('"', "&quot;")
        );
        let items = page_jobs(&html, "mederva").unwrap();
        assert_eq!(items[0]["company"]["small_logo_url"], small);
        let j = transform(items[0].clone()).unwrap();
        assert_eq!(j.company_logo.as_deref(), Some(small));
        assert_eq!(transform(job(json!({}))).unwrap().company_logo, None);
    }

    #[test]
    fn sitemap_lists_companies_not_roles() {
        let xml = r#"<?xml version="1.0"?><urlset>
            <url><loc>https://www.ycombinator.com/jobs/role/software-engineer</loc></url>
            <url><loc>https://www.ycombinator.com/companies/acme/jobs/abc-engineer</loc></url>
            <url><loc>https://www.ycombinator.com/companies/globex/jobs/def-designer</loc></url>
            <url><loc>https://www.ycombinator.com/companies/acme/jobs/ghi-other</loc></url>
        </urlset>"#;
        assert_eq!(company_slugs(xml).unwrap(), ["acme", "globex"]);
    }
}
