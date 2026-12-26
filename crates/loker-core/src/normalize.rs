use crate::country;
use crate::model::{
    Eligibility, Method, Money, NewJob, Pay, PayExtra, PayExtraKind, PayMethod, Percent, Period,
    Scope, Seniority, Workplace,
};

pub fn tidy(job: &mut NewJob) {
    job.title = one_line(&decode_entities(&job.title));
    job.company = one_line(&decode_entities(&job.company));
    job.source_url = clean_url(&job.source_url);
    job.canonical_url = clean_url(&job.canonical_url);
    job.apply_url = non_empty(job.apply_url.take()).map(|u| clean_url(&u));
    job.seniority = non_empty(job.seniority.take());
    job.employment_type = non_empty(job.employment_type.take());
    job.category = non_empty(job.category.take()).map(|c| one_line(&decode_entities(&c)));
    job.description_md = non_empty(job.description_md.take());
    job.company_logo = job.company_logo.take().and_then(|u| logo_url(&u));
    if job.pay.is_none() {
        job.pay = job
            .description_md
            .as_deref()
            .and_then(crate::pay_text::pay_from_text);
    }
}

/// Decode the HTML entities job feeds put in plain-text fields. `&amp;` goes
/// last so `&amp;lt;` stays `&lt;`.
pub fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#039;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

const COMPANY_SUFFIXES: &[&str] = &[
    "inc",
    "llc",
    "ltd",
    "limited",
    "gmbh",
    "corp",
    "corporation",
    "co",
    "plc",
    "pte",
    "pty",
    "sa",
    "sas",
    "bv",
    "ag",
    "oy",
    "ab",
    "srl",
    "sl",
    "kk",
    "tbk",
    "pt",
];

pub fn company_key(name: &str) -> String {
    let mut words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect();
    while words.len() > 1 && COMPANY_SUFFIXES.contains(&words.last().unwrap().as_str()) {
        words.pop();
    }
    words.concat()
}

pub fn title_key(title: &str) -> String {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn clean_url(url: &str) -> String {
    let url = url.trim();
    let (scheme_host, rest) = match url.find("://") {
        Some(i) => {
            let after = &url[i + 3..];
            let end = after.find(['/', '?', '#']).unwrap_or(after.len());
            (
                format!("{}{}", &url[..i + 3], after[..end].to_lowercase()),
                &after[end..],
            )
        }
        None => (String::new(), url),
    };
    let rest = rest.split('#').next().unwrap_or("");
    let Some((path, query)) = rest.split_once('?') else {
        return format!("{scheme_host}{rest}").trim().to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|kv| {
            let key = kv.split('=').next().unwrap_or("");
            !(key.starts_with("utm_") || key == "ref" || key == "source")
        })
        .collect();
    if kept.is_empty() {
        format!("{scheme_host}{path}").trim().to_string()
    } else {
        format!("{scheme_host}{path}?{}", kept.join("&"))
            .trim()
            .to_string()
    }
}

pub const MAX_LOGO_URL: usize = 2048;

pub fn logo_url(url: &str) -> Option<String> {
    let url = url.trim();
    if url.len() > MAX_LOGO_URL
        || !url
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
    {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    let plain = parsed.scheme() == "https"
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none();
    let kept = String::from(parsed);
    (plain && kept.len() <= MAX_LOGO_URL).then_some(kept)
}

pub fn pay(
    min: Option<f64>,
    max: Option<f64>,
    currency: Option<&str>,
    period: Option<&str>,
) -> Option<Pay> {
    let period = pay_period(period?)?;
    pay_from(vec![money(min, max, currency, Some(period))?], vec![], None)
}

pub fn pay_from(base: Vec<Money>, mut extras: Vec<PayExtra>, raw: Option<&str>) -> Option<Pay> {
    let base: Vec<Money> = base
        .into_iter()
        .filter(|m| m.period.is_some() && plausible(m))
        .collect();
    extras.sort_by_key(|e| (e.kind, e.amount.is_none() && e.percent.is_none()));
    extras.dedup_by_key(|e| e.kind);
    if base.is_empty() && extras.is_empty() {
        return None;
    }
    let usd: Vec<(Option<f64>, Option<f64>)> = base.iter().filter_map(usd_month).collect();
    let round = |v: f64| v.round() as u32;
    let usd_month_min = usd.iter().filter_map(|u| u.0).reduce(f64::min).map(round);
    let usd_month_max = usd.iter().filter_map(|u| u.1).reduce(f64::max).map(round);
    let raw = match raw.map(str::trim) {
        Some(r) if !r.is_empty() => r.to_string(),
        _ => pay_text(&base, &extras),
    };
    Some(Pay {
        base,
        extras,
        usd_month_min,
        usd_month_max,
        method: PayMethod::Source,
        raw,
    })
}

pub fn money(
    min: Option<f64>,
    max: Option<f64>,
    currency: Option<&str>,
    period: Option<Period>,
) -> Option<Money> {
    let (min, max) = ends(min, max)?;
    if let (Some(a), Some(b)) = (min, max)
        && b > 10.0 * a
    {
        return None;
    }
    let currency = currency?.trim().to_ascii_uppercase();
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some(Money {
        min,
        max,
        currency,
        period,
        label: None,
    })
}

pub fn percent(min: Option<f64>, max: Option<f64>) -> Option<Percent> {
    let (min, max) = ends(min, max)?;
    [min, max]
        .into_iter()
        .flatten()
        .all(|v| v <= 100.0)
        .then_some(Percent { min, max })
}

fn ends(min: Option<f64>, max: Option<f64>) -> Option<(Option<f64>, Option<f64>)> {
    let ok = |v: Option<f64>| v.filter(|v| v.is_finite() && *v > 0.0);
    match (ok(min), ok(max)) {
        (None, None) => None,
        (Some(a), Some(b)) if a > b => None,
        ends => Some(ends),
    }
}

pub fn pay_period(s: &str) -> Option<Period> {
    let mut found = None;
    for w in s
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let p = match w {
            "hour" | "hourly" | "hr" => Period::Hour,
            "day" | "daily" => Period::Day,
            "week" | "weekly" | "wk" => Period::Week,
            "month" | "monthly" | "mo" => Period::Month,
            "year" | "yearly" | "annual" | "annually" | "annum" | "yr" => Period::Year,
            "1" | "per" | "a" | "salary" | "wage" => continue,
            _ => return None,
        };
        if found.replace(p).is_some_and(|q| q != p) {
            return None;
        }
    }
    found
}

const NEAR_USD: &[&str] = &["USD", "EUR", "GBP", "CHF", "CAD", "AUD", "NZD", "SGD"];

fn plausible(m: &Money) -> bool {
    let Some(f) = m.period.map(Period::per_month) else {
        return true;
    };
    !NEAR_USD.contains(&m.currency.as_str())
        || [m.min, m.max]
            .into_iter()
            .flatten()
            .all(|v| (100.0..=100_000.0).contains(&(v * f)))
}

fn usd_month(m: &Money) -> Option<(Option<f64>, Option<f64>)> {
    let f = m.period?.per_month();
    (m.currency == "USD").then(|| (m.min.map(|v| v * f), m.max.map(|v| v * f)))
}

fn pay_text(base: &[Money], extras: &[PayExtra]) -> String {
    let base = base.iter().map(money_text).collect::<Vec<_>>().join("; ");
    let extras = extras
        .iter()
        .map(|e| {
            let kind = match e.kind {
                PayExtraKind::Equity => "equity",
                PayExtraKind::Bonus => "bonus",
                PayExtraKind::Commission => "commission",
                PayExtraKind::Ote => "OTE",
                PayExtraKind::SignOn => "sign-on bonus",
            };
            match (&e.amount, &e.percent) {
                (Some(m), _) => format!("{kind} {}", money_text(m)),
                (None, Some(p)) => format!("{kind} {}%", span(p.min, p.max)),
                (None, None) => kind.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    match (base.is_empty(), extras.is_empty()) {
        (false, false) => format!("{base} + {extras}"),
        (false, true) => base,
        _ => extras,
    }
}

fn money_text(m: &Money) -> String {
    let label = m
        .label
        .as_ref()
        .map(|l| format!("{l}: "))
        .unwrap_or_default();
    let per = match m.period {
        Some(Period::Hour) => " an hour",
        Some(Period::Day) => " a day",
        Some(Period::Week) => " a week",
        Some(Period::Month) => " a month",
        Some(Period::Year) => " a year",
        None => "",
    };
    let amount = match (m.min, m.max) {
        (None, Some(_)) => format!("up to {} {}", m.currency, span(m.min, m.max)),
        (Some(_), None) => format!("from {} {}", m.currency, span(m.min, m.max)),
        _ => format!("{} {}", m.currency, span(m.min, m.max)),
    };
    format!("{label}{amount}{per}")
}

fn span(min: Option<f64>, max: Option<f64>) -> String {
    match (min, max) {
        (Some(a), Some(b)) if a == b => number(a),
        (Some(a), Some(b)) => format!("{}–{}", number(a), number(b)),
        (Some(v), None) | (None, Some(v)) => number(v),
        (None, None) => String::new(),
    }
}

fn number(v: f64) -> String {
    let cents = (v * 100.0).round() as u64;
    let digits = (cents / 100).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if !cents.is_multiple_of(100) {
        out.push_str(&format!(".{:02}", cents % 100));
    }
    out
}

const LEVEL_WORDS: &[(Seniority, &[&str])] = &[
    (
        Seniority::Intern,
        &[
            "intern",
            "internship",
            "trainee",
            "apprentice",
            "working student",
        ],
    ),
    (
        Seniority::Junior,
        &["junior", "jr", "entry level", "graduate", "new grad"],
    ),
    (Seniority::Mid, &["mid level", "intermediate"]),
    (Seniority::Senior, &["senior", "sr"]),
    (
        Seniority::Lead,
        &["lead", "staff", "principal", "distinguished"],
    ),
    (
        Seniority::Executive,
        &[
            "head of",
            "director",
            "vp",
            "vice president",
            "chief",
            "cto",
            "ceo",
        ],
    ),
];

const NOT_LEVELS: &[&str] = &[
    "member of technical staff",
    "staff accountant",
    "lead generation",
    "lead gen",
    "staf admin",
    "staff admin dokumen",
    "staff admin gudang",
    "staff admin kantor",
    "staff admin operasional",
    "staff admin proyek",
    "staff admin logistik",
    "staff admin toko",
    "staff admin penjualan",
    "staff admin keuangan",
    "staff admin pajak",
    "staff administrasi",
    "staf administrasi",
    "staf sales",
    "staff penjualan",
    "staf penjualan",
    "staf legal",
    "staff produksi",
    "staf produksi",
    "staff gudang",
    "staf gudang",
    "staff keuangan",
    "staf keuangan",
    "staff akuntansi",
    "staf akuntansi",
    "staff pajak",
    "staf pajak",
    "staff hrd",
    "staf hrd",
    "staf hr",
    "staf it",
    "staf marketing",
    "staff pemasaran",
    "staf pemasaran",
    "staff operasional",
    "staf operasional",
    "staff toko",
    "staf toko",
    "staff lapangan",
    "staf lapangan",
    "staff kasir",
    "staf kasir",
];

const NOT_LEVEL_TITLES: &[&str] = &[
    "staff admin",
    "staff sales",
    "staff legal",
    "staff hr",
    "staff it",
    "staff marketing",
];

pub fn seniority(stated: Option<&str>, title: &str) -> Option<Seniority> {
    level_in(title).or_else(|| {
        let stated = stated?;
        level_in(stated).or_else(|| {
            words(stated)
                .contains(" executive ")
                .then_some(Seniority::Executive)
        })
    })
}

fn level_in(text: &str) -> Option<Seniority> {
    let mut t = words(text);
    if NOT_LEVEL_TITLES.contains(&t.trim()) {
        return None;
    }
    for p in NOT_LEVELS {
        t = t.replace(&format!(" {p} "), " ");
    }
    LEVEL_WORDS
        .iter()
        .rev()
        .find(|(_, ws)| ws.iter().any(|w| t.contains(&format!(" {w} "))))
        .map(|(level, _)| *level)
}

fn words(text: &str) -> String {
    let lower = text.to_lowercase();
    let ws: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    format!(" {} ", ws.join(" "))
}

pub fn employment_type(s: &str) -> String {
    let k: String = s
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    match k.as_str() {
        "fulltime" => "full_time".into(),
        "parttime" => "part_time".into(),
        "contractor" | "contract" | "freelance" => "contract".into(),
        "intern" | "internship" => "internship".into(),
        "temporary" | "temp" => "temporary".into(),
        _ => s.trim().to_lowercase().replace([' ', '-'], "_"),
    }
}

const WORLDWIDE: &[&str] = &[
    "anywhere",
    "worldwide",
    "global",
    "anywhere in the world",
    "world",
    "remote anywhere",
];

const REGIONS: &[(&str, &str)] = &[
    ("europe", "Europe"),
    ("european union", "Europe"),
    ("eu", "Europe"),
    ("emea", "EMEA"),
    ("apac", "APAC"),
    ("asia pacific", "APAC"),
    ("asia-pacific", "APAC"),
    ("asia", "Asia"),
    ("southeast asia", "Southeast Asia"),
    ("sea", "Southeast Asia"),
    ("latam", "LATAM"),
    ("latin america", "LATAM"),
    ("americas", "Americas"),
    ("amer", "Americas"),
    ("north america", "North America"),
    ("namer", "North America"),
    ("south america", "South America"),
    ("africa", "Africa"),
    ("middle east", "Middle East"),
    ("oceania", "Oceania"),
];

const NOISE: &[&str] = &[
    "work from home",
    "home based",
    "home-based",
    "full-time",
    "full time",
    "part-time",
    "part time",
    "in-office",
    "in office",
    "on-site",
    "on site",
    "onsite",
    "non-remote",
    "not remote",
    "headquarters",
    "distributed",
    "remotely",
    "remote",
    "hybrid",
    "office",
    "only",
    "based",
    "fully",
    "100%",
    "first",
    "wfh",
    "hq",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    Worldwide,
    Region(&'static str),
    Country(&'static str),
    Subdivision(&'static str),
    City(&'static str),
}

pub fn place(name: &str) -> Option<Place> {
    let p = name.trim();
    let p = p.strip_prefix("the ").map_or(p, str::trim_start);
    if WORLDWIDE.contains(&p) {
        Some(Place::Worldwide)
    } else if let Some((_, r)) = REGIONS.iter().find(|(k, _)| *k == p) {
        Some(Place::Region(r))
    } else if let Some(c) = country::to_alpha2(p) {
        Some(Place::Country(c))
    } else {
        match country::place_country(p) {
            Some((c, true)) => Some(Place::City(c)),
            Some((c, false)) => Some(Place::Subdivision(c)),
            None => None,
        }
    }
}

fn has_phrase(text: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = text[from..].find(phrase) {
        let start = from + rel;
        let end = start + phrase.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return true;
        }
        from = start + text[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn strip_phrase(text: &str, phrase: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(rel) = text[from..].find(phrase) {
        let start = from + rel;
        let end = start + phrase.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            out.push_str(&text[from..start]);
            out.push(' ');
            from = end;
        } else {
            let step = start + text[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[from..step]);
            from = step;
        }
    }
    out.push_str(&text[from..]);
    out
}

fn workplace_in_text(lower: &str) -> Option<Workplace> {
    if has_phrase(lower, "non-remote") || has_phrase(lower, "not remote") {
        return Some(Workplace::Onsite);
    }
    if [
        "remote",
        "remotely",
        "home based",
        "home-based",
        "work from home",
        "wfh",
        "distributed",
    ]
    .iter()
    .any(|w| has_phrase(lower, w))
    {
        return Some(Workplace::Remote);
    }
    if has_phrase(lower, "hybrid") {
        return Some(Workplace::Hybrid);
    }
    if ["in-office", "in office", "on-site", "on site", "onsite"]
        .iter()
        .any(|w| has_phrase(lower, w))
    {
        return Some(Workplace::Onsite);
    }
    None
}

const WRAPPER_PREFIXES: &[&str] = &[
    "anywhere in ",
    "anywhere within ",
    "remote in ",
    "remote within ",
    "remote from ",
    "based in ",
];

fn strip_wrapper(s: &str) -> &str {
    let mut s = s;
    for prefix in WRAPPER_PREFIXES {
        if let Some(rest) = s.strip_prefix(prefix) {
            let rest = rest.trim();
            if !rest.is_empty() {
                s = rest;
                break;
            }
        }
    }
    for suffix in [
        "(remote)",
        "(hybrid)",
        "(onsite)",
        "(on-site)",
        "(in-office)",
        "(full-time)",
        "(part-time)",
    ] {
        if let Some(rest) = s.strip_suffix(suffix) {
            let rest = rest.trim();
            if !rest.is_empty() {
                s = rest;
                break;
            }
        }
    }
    s
}

fn strip_workplace_edges(s: &str) -> &str {
    let mut s = strip_wrapper(s.trim());
    for prefix in [
        "remote - ",
        "remote – ",
        "remote — ",
        "remote- ",
        "remote -",
        "hybrid - ",
        "hybrid – ",
        "hybrid — ",
        "onsite - ",
        "on-site - ",
        "in-office - ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let rest = rest.trim();
            if !rest.is_empty() {
                s = rest;
                break;
            }
        }
    }
    for suffix in [
        " - remote",
        " – remote",
        " — remote",
        "- remote",
        " -remote",
        " - hybrid",
        " – hybrid",
        " — hybrid",
        " - onsite",
        " - on-site",
        " - in-office",
    ] {
        if let Some(rest) = s.strip_suffix(suffix) {
            let rest = rest.trim();
            if !rest.is_empty() {
                s = rest;
                break;
            }
        }
    }
    s
}

fn is_workplace_only(s: &str) -> bool {
    let mut p = s.trim().to_string();
    for n in NOISE {
        p = strip_phrase(&p, n);
    }
    p.split_whitespace()
        .all(|w| w.chars().all(|c| !c.is_alphanumeric()))
}

fn single_country(raw: &str) -> Option<String> {
    let chunk = strip_workplace_edges(raw);
    if !chunk.is_empty() && country::to_alpha2(chunk).is_some() {
        return Some(chunk.to_string());
    }
    let s = raw.trim();
    if let Some((before, rest)) = s.split_once('(')
        && let Some(inner) = rest.strip_suffix(')')
        && is_workplace_only(before)
    {
        let inner = inner.trim();
        if !inner.is_empty() && country::to_alpha2(inner).is_some() {
            return Some(inner.to_string());
        }
    }
    None
}

fn split_dash_left(s: &str) -> Option<(&str, &str)> {
    [" - ", " – ", " — "]
        .iter()
        .filter_map(|sep| s.split_once(sep))
        .min_by_key(|(l, _)| l.len())
}

fn split_dash_right(s: &str) -> Option<(&str, &str)> {
    [" - ", " – ", " — "]
        .iter()
        .filter_map(|sep| s.rsplit_once(sep))
        .max_by_key(|(l, _)| l.len())
}

fn joined_country<'a>(
    first: &'a str,
    second: &'a str,
) -> Option<(Option<&'a str>, String, Option<&'a str>)> {
    let a = strip_workplace_edges(first);
    let b = strip_workplace_edges(second);
    let joined = format!("{a}, {b}");
    if country::to_alpha2(&joined).is_some() {
        return Some((None, joined, None));
    }
    let first_t = first.trim();
    let second_t = second.trim();
    if let Some((before, inner_a)) = first_t.split_once('(')
        && let Some(inner_b) = second_t.strip_suffix(')')
        && is_workplace_only(before)
    {
        let joined = format!("{}, {}", inner_a.trim(), inner_b.trim());
        if country::to_alpha2(&joined).is_some() {
            return Some((None, joined, None));
        }
    }
    if let Some((b_head, tail)) = split_dash_left(second_t) {
        let joined = format!("{a}, {}", strip_wrapper(b_head.trim()));
        if country::to_alpha2(&joined).is_some() {
            let tail = tail.trim();
            return Some((None, joined, (!tail.is_empty()).then_some(tail)));
        }
    }
    if let Some((lead, a_tail)) = split_dash_right(first_t) {
        let joined = format!("{}, {b}", strip_wrapper(a_tail.trim()));
        if country::to_alpha2(&joined).is_some() {
            let lead = lead.trim();
            return Some(((!lead.is_empty()).then_some(lead), joined, None));
        }
    }
    None
}

fn parse_chunk(
    chunk: &str,
    parts: &mut Vec<String>,
    worldwide: &mut bool,
    has_place_text: &mut bool,
) {
    for sub in chunk
        .split(" - ")
        .flat_map(|p| p.split(" – "))
        .flat_map(|p| p.split(" — "))
        .flat_map(|p| p.split("- "))
        .flat_map(|p| p.split(" -"))
    {
        let trimmed = strip_wrapper(sub.trim());
        if !trimmed.is_empty() && country::to_alpha2(trimmed).is_some() {
            *has_place_text = true;
            parts.push(trimmed.to_string());
            continue;
        }
        let split_and = place(trimmed).is_none();
        let pieces: Vec<&str> = if split_and {
            trimmed
                .split(" & ")
                .flat_map(|p| p.split(" and "))
                .collect()
        } else {
            vec![trimmed]
        };
        for piece in pieces {
            for part in piece.split(['(', ')']) {
                let mut p = part
                    .trim()
                    .trim_matches(|c: char| c == '-' || c == '–' || c == '—')
                    .trim()
                    .to_string();
                if WORLDWIDE.contains(&p.as_str()) {
                    *worldwide = true;
                    continue;
                }
                for prefix in WRAPPER_PREFIXES {
                    if let Some(rest) = p.strip_prefix(prefix) {
                        let rest = rest.trim();
                        if !rest.is_empty() {
                            p = rest.to_string();
                            break;
                        }
                    }
                }
                for n in NOISE {
                    p = strip_phrase(&p, n);
                }
                let p = p.split_whitespace().collect::<Vec<_>>().join(" ");
                let p = p
                    .trim_matches(|c: char| c == '-' || c == '–' || c == '—' || c == ':')
                    .trim();
                if !p.is_empty() {
                    *has_place_text = true;
                    parts.push(p.to_string());
                }
            }
        }
    }
}

fn joined_places(p: &str) -> Vec<Place> {
    if p.contains('-') {
        let segs: Vec<&str> = p
            .split('-')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if let Some(&first) = segs.first()
            && !matches!(first, "non" | "ex" | "not" | "outside")
        {
            let hits: Vec<Place> = segs
                .into_iter()
                .filter(|s| s.len() >= 3)
                .filter_map(|s| {
                    place(s).filter(|pl| match pl {
                        Place::Country(_) | Place::Subdivision(_) => true,
                        Place::Region(_) => s.len() >= 4,
                        Place::Worldwide | Place::City(_) => false,
                    })
                })
                .collect();
            if !hits.is_empty() {
                return hits;
            }
        }
    }
    let words: Vec<&str> = p.split_whitespace().collect();
    if (2..=5).contains(&words.len()) {
        for k in 1..words.len() {
            let left = words[..k].join(" ");
            let right = words[k..].join(" ");
            let left_ok = left.len() != 2 || !country::is_subdivision_code(&left);
            let right_ok = right.len() != 2 || !country::is_subdivision_code(&right);
            match (place(&left), place(&right)) {
                (Some(Place::Country(c1)), Some(Place::City(c2) | Place::Subdivision(c2)))
                    if left_ok && c1 == c2 =>
                {
                    return vec![Place::Country(c1)];
                }
                (Some(Place::City(c1) | Place::Subdivision(c1)), Some(Place::Country(c2)))
                    if right_ok && c1 == c2 =>
                {
                    return vec![Place::Country(c2)];
                }
                _ => {}
            }
        }
    }
    Vec::new()
}

fn split_or_groups(group: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = group.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let sep = &bytes[i..i + 4];
        let is_or_space = sep.eq_ignore_ascii_case(b" or ");
        let is_or_comma = sep.eq_ignore_ascii_case(b" or,");
        if is_or_space || is_or_comma {
            let uppercase_or = &bytes[i + 1..i + 3] == b"OR";
            let after_comma = group[..i].trim_end().ends_with(',');
            if !(is_or_space && uppercase_or && after_comma) {
                out.push(group[start..i].to_lowercase());
                start = i + 4;
                i = start;
                continue;
            }
        }
        i += 1;
    }
    out.push(group[start..].to_lowercase());
    out
}

fn resolve_country_list(parts: &[String]) -> Option<Vec<Option<Place>>> {
    if parts.is_empty() {
        return None;
    }
    let mut found: Vec<Option<Place>> = Vec::with_capacity(parts.len());
    let mut country_idxs: Vec<(usize, &'static str)> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        match place(p) {
            Some(pl @ Place::Country(c)) => {
                found.push(Some(pl));
                country_idxs.push((i, c));
            }
            Some(pl @ (Place::Region(_) | Place::Worldwide)) => found.push(Some(pl)),
            _ => return None,
        }
    }
    let is_sub = |p: &str, c: &str| {
        country::is_subdivision_of(p, c) || country::state_also_country(p) == Some(c)
    };
    if country_idxs.len() == 2 {
        let ((i0, c0), (i1, c1)) = (country_idxs[0], country_idxs[1]);
        if c0 != c1 {
            if is_sub(&parts[i0], c1) {
                found[i0] = Some(Place::Subdivision(c1));
            } else if is_sub(&parts[i1], c0) {
                found[i1] = Some(Place::Subdivision(c0));
            }
        }
    } else if parts.len() >= 4
        && parts.len().is_multiple_of(2)
        && let Some(Place::Country(c)) = found[1]
        && (0..parts.len()).step_by(2).all(|k| {
            is_sub(&parts[k], c) && matches!(found[k + 1], Some(Place::Country(x)) if x == c)
        })
    {
        for k in (0..parts.len()).step_by(2) {
            found[k] = Some(Place::Subdivision(c));
        }
    }
    Some(found)
}

pub fn eligibility_from_text(text: &str, remote: Option<bool>) -> Eligibility {
    let raw = text.trim();
    let lower = raw.to_lowercase();
    let workplace = match remote {
        Some(true) => Some(Workplace::Remote),
        Some(false) => Some(Workplace::Onsite),
        None => workplace_in_text(&lower),
    };

    let mut countries = Vec::new();
    let mut regions = Vec::new();
    let mut worldwide = false;
    let mut unmapped = Vec::new();
    let mut city_countries = Vec::new();
    let mut has_place_text = false;
    let is_code = |p: &str| p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic());
    let country_of = |pl: &Option<Place>| match pl {
        Some(Place::Country(c) | Place::Subdivision(c) | Place::City(c)) => Some(*c),
        _ => None,
    };

    struct ResolvedGroup {
        parts: Vec<String>,
        found: Vec<Option<Place>>,
        namesake: Vec<bool>,
    }
    let mut resolved_groups: Vec<ResolvedGroup> = Vec::new();
    for raw_group in raw.split([';', '/', '|', '+']) {
        for group in split_or_groups(raw_group) {
            let mut parts: Vec<String> = Vec::new();
            let comma_chunks: Vec<&str> = group.split(',').collect();
            let mut ci = 0;
            while ci < comma_chunks.len() {
                if ci + 1 < comma_chunks.len()
                    && let Some((lead, joined, trail)) =
                        joined_country(comma_chunks[ci], comma_chunks[ci + 1])
                {
                    if let Some(lead) = lead {
                        parse_chunk(
                            strip_wrapper(lead),
                            &mut parts,
                            &mut worldwide,
                            &mut has_place_text,
                        );
                    }
                    has_place_text = true;
                    parts.push(joined);
                    if let Some(trail) = trail {
                        parse_chunk(
                            strip_wrapper(trail),
                            &mut parts,
                            &mut worldwide,
                            &mut has_place_text,
                        );
                    }
                    ci += 2;
                    continue;
                }
                if let Some(single) = single_country(comma_chunks[ci]) {
                    has_place_text = true;
                    parts.push(single);
                    ci += 1;
                    continue;
                }
                let chunk = strip_wrapper(comma_chunks[ci].trim());
                parse_chunk(chunk, &mut parts, &mut worldwide, &mut has_place_text);
                ci += 1;
            }
            if let Some(found) = resolve_country_list(&parts) {
                let namesake = vec![false; parts.len()];
                resolved_groups.push(ResolvedGroup {
                    parts,
                    found,
                    namesake,
                });
                continue;
            }
            let named: Vec<Option<Place>> = parts
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    if is_code(p) {
                        None
                    } else if i > 0 && country::au_state_code(p) {
                        Some(Place::Subdivision("AU"))
                    } else {
                        place(p)
                    }
                })
                .collect();
            let mut found: Vec<Option<Place>> = named.clone();
            let mut namesake = vec![false; parts.len()];
            for (i, p) in parts.iter().enumerate() {
                if !is_code(p) {
                    continue;
                }
                let after_place =
                    i > 0 && !matches!(found[i - 1], Some(Place::Region(_) | Place::Worldwide));
                if !after_place {
                    if i + 1 < parts.len() && country::is_subdivision_code(p) {
                        let next_place = named[i + 1].or_else(|| {
                            let q = &parts[i + 1];
                            (is_code(q) && (!country::is_subdivision_code(q) || parts.len() >= 3))
                                .then(|| country::to_alpha2(q).map(Place::Country))
                                .flatten()
                        });
                        found[i] = match next_place {
                            Some(Place::Region(_) | Place::Worldwide) => place(p),
                            Some(Place::Country(c) | Place::Subdivision(c)) => {
                                let has_foreign = parts.iter().enumerate().any(|(k, q)| {
                                    k != i
                                        && k != i + 1
                                        && matches!(
                                            place(q),
                                            Some(
                                                Place::Country(o)
                                                    | Place::Subdivision(o)
                                                    | Place::City(o)
                                            ) if o != c && !country::is_subdivision_of(q, c)
                                        )
                                });
                                if country::to_alpha2(p) == Some(c) {
                                    Some(Place::Country(c))
                                } else if country::is_subdivision_of(p, c) && !has_foreign {
                                    Some(Place::Subdivision(c))
                                } else {
                                    place(p)
                                }
                            }
                            Some(Place::City(c)) => {
                                if country::to_alpha2(p) == Some(c) {
                                    Some(Place::Country(c))
                                } else if country::is_subdivision_of(p, c) && parts.len() == 2 {
                                    Some(Place::City(c))
                                } else {
                                    place(p)
                                }
                            }
                            None => None,
                        };
                    } else {
                        found[i] = place(p);
                    }
                    continue;
                }
                if let Some(Place::Country(prev)) = found[i - 1]
                    && let Some(c) = country::to_alpha2(p)
                {
                    let has_foreign = parts.iter().enumerate().any(|(k, q)| {
                        k != i
                            && k != i - 1
                            && matches!(
                                place(q),
                                Some(Place::Country(o) | Place::Subdivision(o) | Place::City(o))
                                    if o != prev && !country::is_subdivision_of(q, prev)
                            )
                    });
                    let after_city_country =
                        i >= 2 && matches!(found[i - 2], Some(Place::City(c0)) if c0 == prev);
                    if !country::is_subdivision_of(p, prev) || has_foreign || after_city_country {
                        found[i] = Some(Place::Country(c));
                        continue;
                    }
                }
                let between_city_and_country =
                    if let Some(Some(Place::Country(c2))) = named.get(i + 1) {
                        match found[i - 1] {
                            None => true,
                            Some(Place::City(c1) | Place::Subdivision(c1)) if c1 == *c2 => {
                                country::to_alpha2(p) != Some(c1)
                            }
                            Some(Place::City(c1) | Place::Subdivision(c1)) => {
                                country::is_subdivision_of(p, c2)
                                    || (!country::is_subdivision_of(p, c1)
                                        && country::to_alpha2(p).is_none())
                            }
                            _ => false,
                        }
                    } else {
                        false
                    };
                if between_city_and_country && let Some(Some(Place::Country(c))) = named.get(i + 1)
                {
                    found[i] = Some(Place::Subdivision(c));
                    continue;
                }
                if parts.len() >= 3
                    && let Some(Place::City(c0)) = found[i - 1]
                    && let Some(c1) = country::to_alpha2(p)
                    && c1 != c0
                    && !country::is_subdivision_of(p, c0)
                {
                    let owned_by_next = parts.get(i + 1).is_some_and(|q| {
                        country::to_alpha2(q).is_some_and(|c2| country::is_subdivision_of(p, c2))
                    });
                    if !owned_by_next {
                        found[i] = Some(Place::Country(c1));
                        continue;
                    }
                }
                let near = found[..i]
                    .iter()
                    .rev()
                    .find_map(country_of)
                    .or_else(|| named[i + 1..].iter().find_map(country_of));
                found[i] = country::code_after_place(p, near).map(|c| {
                    if country::is_subdivision_of(p, c) && country::to_alpha2(p) != Some(c) {
                        Place::Subdivision(c)
                    } else {
                        Place::Country(c)
                    }
                });
                if let (
                    Some(Place::City(city)),
                    Some(Place::Country(code) | Place::Subdivision(code)),
                ) = (found[i - 1], found[i])
                    && city == code
                {
                    found[i] = Some(Place::City(city));
                }
            }
            for i in 0..parts.len() {
                if let Some(sc) = country::state_also_country(&parts[i]) {
                    let has_same = found
                        .iter()
                        .enumerate()
                        .any(|(j, pl)| j != i && country_of(pl) == Some(sc));
                    let followed_by_same =
                        matches!(found.get(i + 1), Some(Some(Place::Country(c))) if *c == sc);
                    let has_other = found.iter().enumerate().any(|(j, pl)| {
                        j != i
                            && !(followed_by_same && j < i && matches!(pl, Some(Place::City(_))))
                            && matches!(country_of(pl), Some(c) if c != sc)
                    });
                    if has_same && !has_other {
                        found[i] = Some(Place::Subdivision(sc));
                    }
                }
            }
            for i in 0..parts.len() {
                if namesake[i] {
                    continue;
                }
                match found[i] {
                    Some(Place::City(c1) | Place::Subdivision(c1)) => {
                        if is_code(&parts[i]) && country::to_alpha2(&parts[i]) == Some(c1) {
                            continue;
                        }
                        if found[..i]
                            .iter()
                            .any(|pl| matches!(pl, Some(Place::Country(_))))
                        {
                            continue;
                        }
                        let confirmed = found[i + 1..].iter().enumerate().any(|(off, pl)| {
                            let j = i + 1 + off;
                            matches!(pl, Some(Place::Country(c) | Place::Subdivision(c)) if *c == c1)
                                || (is_code(&parts[j]) && country::to_alpha2(&parts[j]) == Some(c1))
                        });
                        if confirmed {
                            continue;
                        }
                        let at_start_or_repeat = parts[..i].iter().all(|prev| prev == &parts[i]);
                        for j in (i + 1)..parts.len() {
                            match found[j] {
                                None => continue,
                                Some(Place::City(_)) if parts[j] == parts[i] => continue,
                                Some(Place::City(_)) => break,
                                Some(Place::Subdivision(c2)) if c2 != c1 => {
                                    let other_place = found[j + 1..].iter().any(|pl| {
                                        matches!(pl, Some(Place::City(_)))
                                            || country_of(pl).is_some_and(|c| c != c2)
                                    });
                                    if !other_place {
                                        namesake[i] = true;
                                    }
                                    break;
                                }
                                Some(Place::Country(c2)) if c2 != c1 => {
                                    let more_places = found[j + 1..].iter().any(|pl| pl.is_some());
                                    if matches!(found[i], Some(Place::City(_)))
                                        && at_start_or_repeat
                                        && !country::is_city_state(c2)
                                        && !more_places
                                    {
                                        namesake[i] = true;
                                    }
                                    break;
                                }
                                _ => break,
                            }
                        }
                    }
                    Some(Place::Country(c1)) if i == 0 && !is_code(&parts[0]) => {
                        if let Some(Some(Place::Subdivision(c2))) = found.get(1)
                            && *c2 != c1
                        {
                            let all_same = found[1..]
                                .iter()
                                .all(|pl| country_of(pl).is_none_or(|c| c == *c2));
                            let code_sub = is_code(&parts[1]) || country::au_state_code(&parts[1]);
                            let has_country = found[2..]
                                .iter()
                                .any(|pl| matches!(pl, Some(Place::Country(c)) if *c == *c2));
                            if all_same && (code_sub || has_country) {
                                namesake[i] = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
            resolved_groups.push(ResolvedGroup {
                parts,
                found,
                namesake,
            });
        }
    }

    let has_subdivision_of = |target: &str| {
        resolved_groups.iter().any(|g| {
            g.found
                .iter()
                .zip(&g.namesake)
                .any(|(pl, &ns)| !ns && matches!(pl, Some(Place::Subdivision(c)) if *c == target))
        })
    };
    let has_other_country_than = |target: &str| {
        resolved_groups.iter().any(|g| {
            g.parts
                .iter()
                .zip(&g.found)
                .zip(&g.namesake)
                .any(|((p, pl), &ns)| {
                    !ns && country::state_also_country(p) != Some(target)
                        && matches!(
                            pl,
                            Some(Place::Country(c) | Place::Subdivision(c) | Place::City(c))
                                if *c != target
                        )
                })
        })
    };
    let rewrites: Vec<(usize, usize, &'static str)> = resolved_groups
        .iter()
        .enumerate()
        .flat_map(|(gi, g)| {
            let non_ns_count = g
                .found
                .iter()
                .zip(g.namesake.iter())
                .filter(|(pl, ns)| !**ns && pl.is_some())
                .count();
            let mut hits = Vec::new();
            if non_ns_count == 1 {
                for i in 0..g.parts.len() {
                    if !g.namesake[i]
                        && let Some(sc) = country::state_also_country(&g.parts[i])
                        && matches!(g.found[i], Some(Place::Country(_)))
                        && has_subdivision_of(sc)
                        && !has_other_country_than(sc)
                    {
                        hits.push((gi, i, sc));
                    }
                }
            }
            hits
        })
        .collect();
    for (gi, i, sc) in rewrites {
        resolved_groups[gi].found[i] = Some(Place::Subdivision(sc));
    }

    for g in resolved_groups {
        let group_has_place = g
            .found
            .iter()
            .zip(&g.namesake)
            .any(|(pl, &ns)| !ns && pl.is_some());
        for (i, p) in g.parts.iter().enumerate() {
            if g.namesake[i] {
                continue;
            }
            match g.found[i] {
                Some(Place::Worldwide) => worldwide = true,
                Some(Place::Region(r)) => regions.push(r.to_string()),
                Some(Place::Country(c) | Place::Subdivision(c)) => countries.push(c.to_string()),
                Some(Place::City(c)) => city_countries.push(c.to_string()),
                None => {
                    let joined = if group_has_place {
                        Vec::new()
                    } else {
                        joined_places(p)
                    };
                    if joined.is_empty() {
                        unmapped.push(p.to_string());
                    } else {
                        for pl in joined {
                            match pl {
                                Place::Worldwide => worldwide = true,
                                Place::Region(r) => regions.push(r.to_string()),
                                Place::Country(c) | Place::Subdivision(c) => {
                                    countries.push(c.to_string())
                                }
                                Place::City(c) => city_countries.push(c.to_string()),
                            }
                        }
                    }
                }
            }
        }
    }
    let only_cities =
        countries.is_empty() && regions.is_empty() && !worldwide && !city_countries.is_empty();
    countries.extend(city_countries);
    countries.sort();
    countries.dedup();
    regions.sort();
    regions.dedup();

    let unmapped_note =
        (!unmapped.is_empty()).then(|| format!("unmapped: {}", unmapped.join(", ")));
    let base = |scope, confidence: f64, evidence: Option<String>| {
        Eligibility {
            confidence,
            evidence,
            raw: (!raw.is_empty()).then(|| raw.to_string()),
            ..Eligibility::unknown(Method::Rules)
        }
        .with_scope(scope)
    };

    match workplace {
        Some(Workplace::Onsite) => Eligibility {
            onsite_city: (has_place_text && !raw.is_empty()).then(|| raw.to_string()),
            countries,
            ..base(Scope::Onsite, 0.85, None)
        },
        Some(Workplace::Hybrid) => Eligibility {
            onsite_city: (has_place_text && !raw.is_empty()).then(|| raw.to_string()),
            countries,
            ..base(Scope::Hybrid, 0.85, None)
        },
        Some(Workplace::Remote) if only_cities => Eligibility {
            countries,
            ..base(
                Scope::Unknown,
                0.5,
                Some("names a city, not where remote work may be done from".into()),
            )
        },
        Some(Workplace::Remote) => {
            if !regions.is_empty() {
                Eligibility {
                    regions,
                    countries,
                    ..base(Scope::Region, 0.7, unmapped_note)
                }
            } else if !countries.is_empty() {
                let conf = if unmapped.is_empty() { 0.75 } else { 0.6 };
                Eligibility {
                    countries,
                    ..base(Scope::Countries, conf, unmapped_note)
                }
            } else if worldwide {
                base(Scope::Worldwide, 0.8, None)
            } else {
                // Remote, but not where: the one case `scope` never had a word for.
                let why = unmapped_note.unwrap_or_else(|| "remote, no region stated".into());
                Eligibility {
                    workplace: Workplace::Remote,
                    ..base(Scope::Unknown, 0.3, Some(why))
                }
            }
        }
        None | Some(Workplace::Unknown) if raw.is_empty() => {
            base(Scope::Unknown, 0.2, Some("no location given".into()))
        }
        None | Some(Workplace::Unknown) if !countries.is_empty() || !regions.is_empty() => {
            let places = [regions.as_slice(), countries.as_slice()]
                .concat()
                .join(", ");
            Eligibility {
                regions,
                countries,
                ..base(
                    Scope::Unknown,
                    0.5,
                    Some(format!("lists {places}; doesn't say remote or on-site")),
                )
            }
        }
        None | Some(Workplace::Unknown) => base(
            Scope::Unknown,
            0.3,
            Some(format!("location \"{raw}\" doesn't say remote or on-site")),
        ),
    }
}
