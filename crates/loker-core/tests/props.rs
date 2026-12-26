use std::collections::BTreeSet;
use std::io::Write;

use chrono::Utc;
use ephyra::prelude::*;
use isocountry::CountryCode;
use loker_core::api::{SearchParams, search_jobs};
use loker_core::board::{Ats, Board, valid_slug};
use loker_core::classify::{classify, classify_with};
use loker_core::country::{is_subdivision_of, place_country, state_also_country, to_alpha2};
use loker_core::dedup::{self, Linked, Member, Plan};
use loker_core::experience_text::{experience_from_field, experience_from_text};
use loker_core::model::{
    Eligibility, Elsewhere, Method, NewJob, Period, Scope, SourceKind, Workplace,
};
use loker_core::normalize::{clean_url, company_key, eligibility_from_text, money, title_key};
use loker_core::pay_text::pay_from_text;
use loker_core::role::{JobRole, Modifier, Role, RoleFilter, RoleMethod};
use loker_core::role_model::{DEFAULT_MODEL_BYTES, LOCAL_MIN_CONFIDENCE, LocalRoleModel};
use loker_core::store::{Batch, SourceMeta, Store};
use loker_core::visa_text::visa_from_text;

fn shrink_str(
    s: &str,
    visit: &mut dyn FnMut(String) -> std::ops::ControlFlow<()>,
) -> std::ops::ControlFlow<()> {
    if s.is_empty() {
        return std::ops::ControlFlow::Continue(());
    }
    visit(String::new())?;
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > 1 {
        let mid = chars.len() / 2;
        visit(chars[..mid].iter().collect())?;
        visit(chars[mid..].iter().collect())?;
        visit(chars[..chars.len() - 1].iter().collect())?;
        visit(chars[1..].iter().collect())?;
    }
    std::ops::ControlFlow::Continue(())
}

fn small_text_gen() -> impl Gen<Value = String> {
    gen_small_text.with_shrink(|s: &String, v| shrink_str(s, v))
}

fn cfg(tests: u64) -> Config {
    Config::default().tests(tests)
}

fn gen_role(g: &mut Source) -> Role {
    Role::ALL[g.int(0..Role::ALL.len())]
}

fn gen_modifier(g: &mut Source) -> Modifier {
    Modifier::ALL[g.int(0..Modifier::ALL.len())]
}

fn gen_job_role(g: &mut Source) -> JobRole {
    let primary = gen_role(g);
    let n_sec = g.int(0..=2usize);
    let secondary = (0..n_sec).map(|_| gen_role(g)).collect();
    let n_mod = g.int(0..=Modifier::ALL.len());
    let modifiers = (0..n_mod).map(|_| gen_modifier(g)).collect();
    JobRole {
        primary,
        secondary,
        modifiers,
        method: RoleMethod::Title,
        confidence: 0.9,
        evidence: None,
        version: loker_core::role::VERSION,
    }
}

fn gen_role_filter(g: &mut Source) -> RoleFilter {
    if g.bool_with(0.85) {
        RoleFilter::Role(gen_role(g))
    } else {
        RoleFilter::Modifier(gen_modifier(g))
    }
}

fn dummy_job(source: &str, id: &str, title: &str, company: &str, desc: Option<String>) -> NewJob {
    NewJob {
        source_id: source.into(),
        source_job_id: id.into(),
        source_url: format!("https://example.com/{source}/{id}"),
        canonical_url: format!("https://example.com/{source}/{id}"),
        apply_url: None,
        title: title.into(),
        company: company.into(),
        company_logo: None,
        seniority: None,
        employment_type: None,
        category: None,
        eligibility: Eligibility::unknown(Method::Rules),
        pay: None,
        tech_tags: Vec::new(),
        description_md: desc,
        posted_at: None,
        expires_at: None,
        visa: None,
        experience: None,
        raw: serde_json::Value::Null,
    }
}

fn gen_small_text(g: &mut Source) -> String {
    const PIECES: &[&str] = &[
        "",
        " ",
        "\n",
        "Senior",
        "Engineer",
        "Backend",
        "AI",
        "ML",
        "Remote",
        "US",
        "EUR",
        "USD",
        "CAD",
        "GBP",
        "ZAR",
        "$",
        "€",
        "£",
        "100k",
        "120,000",
        "180,000",
        "50",
        "0",
        "-",
        "to",
        "/yr",
        "/mo",
        "/hr",
        "per year",
        "salary",
        "bonus",
        "equity",
        "Series A",
        "ARR",
        "3+ years",
        "5-7 years",
        "0 years",
        "preferred",
        "required",
        "visa",
        "sponsorship",
        "H-1B",
        "not offered",
        "authorized to work",
        "\"quoted\"",
        "AND",
        "OR",
        "NOT",
        "NEAR",
        "*",
        "^",
        ":",
        "(",
        ")",
        "日本語",
        "café",
        "—",
    ];
    let n = g.int(0..=16usize);
    let mut out = String::new();
    for i in 0..n {
        if i > 0 {
            out.push(if g.bool_with(0.85) { ' ' } else { '\n' });
        }
        if g.bool_with(0.85) {
            out.push_str(PIECES[g.int(0..PIECES.len())]);
        } else {
            out.push_str(&g.draw(&gens::string_len(gens::char(), 0..=8)));
        }
    }
    out
}

#[test]
fn role_bits_agree_with_matches() {
    let make = |g: &mut Source| {
        let role = gen_job_role(g);
        let n = g.int(0..=6usize);
        let filters: Vec<RoleFilter> = (0..n).map(|_| gen_role_filter(g)).collect();
        (role, filters)
    };
    check(&cfg(1000), make, |(role, filters)| {
        let bit_hit = (role.bits() & RoleFilter::mask(&filters)) != 0;
        bit_hit == role.matches(&filters)
    })
    .assert_passed();
}

#[test]
fn dedup_cluster_invariants() {
    const SOURCES: &[&str] = &["wwr", "remoteok", "jobicy", "ashby:a", "greenhouse:b"];
    const CANONS: &[&str] = &["j_1", "j_2", "j_3", "j_4", "j_5"];
    let make = |g: &mut Source| {
        let co = if g.bool_with(0.1) {
            String::new()
        } else {
            "acme".into()
        };
        let ti = if g.bool_with(0.1) {
            String::new()
        } else {
            "engineer".into()
        };
        let n = g.int(0..=8usize);
        let members: Vec<Member> = (0..n)
            .map(|i| Member {
                source_id: SOURCES[g.int(0..SOURCES.len())].into(),
                source_job_id: format!("id_{i}"),
                canonical_id: CANONS[g.int(0..CANONS.len())].into(),
            })
            .collect();
        ((co, ti), members)
    };
    check(&cfg(1000), make, |(key, members)| {
        let plan = dedup::cluster(&key, &members);
        let unique_sources: BTreeSet<&str> = members.iter().map(|m| m.source_id.as_str()).collect();
        if members.len() <= 1 || key.0.is_empty() || key.1.is_empty() || unique_sources.len() == 1 {
            return plan == Plan::Keep;
        }
        match plan {
            Plan::Keep => false,
            Plan::Merge { into, moves } => {
                unique_sources.len() == members.len()
                    && into == members[0].canonical_id
                    && moves
                        .iter()
                        .all(|&i| i < members.len() && members[i].canonical_id != into)
                    && (0..members.len())
                        .filter(|&i| members[i].canonical_id != into)
                        .count()
                        == moves.len()
            }
            Plan::Split { evict } => {
                unique_sources.len() < members.len() && {
                    let evicted: BTreeSet<usize> = evict.into_iter().collect();
                    let mut kept = BTreeSet::new();
                    (0..members.len())
                        .filter(|i| !evicted.contains(i))
                        .all(|i| kept.insert(members[i].canonical_id.as_str()))
                }
            }
        }
    })
    .assert_passed();
}

#[test]
fn dedup_resolve_is_order_independent_and_prefers_places() {
    const SOURCES: &[&str] = &["wwr", "remoteok", "jobicy", "ashby:a", "greenhouse:b"];
    const COUNTRIES: &[&str] = &["US", "DE", "ID", "GB"];
    const CATS: &[&str] = &["Engineering", "Backend", "AI", "Data"];
    let make = |g: &mut Source| {
        let n = g.int(1..=6usize);
        let mut linked = Vec::with_capacity(n);
        for i in 0..n {
            let kind = if g.bool() {
                SourceKind::Employer
            } else {
                SourceKind::Aggregator
            };
            let source_id = SOURCES[g.int(0..SOURCES.len())].to_string();
            let source_job_id = format!("j{i}");
            let live = g.bool_with(0.7);
            let job = if g.bool_with(0.85) {
                let mut j = dummy_job(
                    &source_id,
                    &source_job_id,
                    &format!("Engineer {i}"),
                    "Acme",
                    Some(format!("desc {i}")),
                );
                let mut e = Eligibility::unknown(Method::Rules);
                e.workplace = if g.bool() {
                    Workplace::Remote
                } else {
                    Workplace::Unknown
                };
                e.elsewhere = if g.bool() {
                    Elsewhere::Excluded
                } else {
                    Elsewhere::Open
                };
                if g.bool() {
                    e.countries
                        .push(COUNTRIES[g.int(0..COUNTRIES.len())].into());
                }
                e.confidence = g.int(1..=9u32) as f64 / 10.0;
                j.eligibility = e;
                if g.bool() {
                    j.category = Some(CATS[g.int(0..CATS.len())].into());
                }
                Some(j)
            } else {
                None
            };
            linked.push(Linked {
                kind,
                source_id,
                source_job_id,
                job,
                live,
            });
        }
        let mut perm = linked.clone();
        for i in (1..perm.len()).rev() {
            let j = g.int(0..=i);
            perm.swap(i, j);
        }
        (linked, perm)
    };
    check(&cfg(500), make, |(linked, perm)| {
        let any_live = linked.iter().any(|l| l.live);
        let contributors_have_places = linked.iter().any(|l| {
            (l.live || !any_live)
                && l.job.as_ref().is_some_and(|j| {
                    !j.eligibility.countries.is_empty()
                        || !j.eligibility.regions.is_empty()
                        || j.eligibility.onsite_city.is_some()
                })
        });
        let a = dedup::resolve(linked);
        let b = dedup::resolve(perm);
        match (a, b) {
            (None, None) => true,
            (Some(ra), Some(rb)) => {
                let resolved_has_places = !ra.job.eligibility.countries.is_empty()
                    || !ra.job.eligibility.regions.is_empty()
                    || ra.job.eligibility.onsite_city.is_some();
                ra.active == rb.active
                    && ra.active == any_live
                    && ra.job.title == rb.job.title
                    && ra.job.company == rb.job.company
                    && ra.job.eligibility == rb.job.eligibility
                    && ra.job.category == rb.job.category
                    && (!contributors_have_places || resolved_has_places)
            }
            _ => false,
        }
    })
    .assert_passed();
}

#[test]
fn local_role_model_refuses_corrupt_bytes_without_panicking() {
    let raw_payload = {
        let mut out = Vec::new();
        std::io::Read::read_to_end(
            &mut flate2::read::ZlibDecoder::new(DEFAULT_MODEL_BYTES),
            &mut out,
        )
        .unwrap();
        out
    };
    let make = move |g: &mut Source| match g.int(0..3u8) {
        0 => {
            let len = g.int(0..=128usize);
            (0..len).map(|_| g.int(0..=255u8)).collect::<Vec<u8>>()
        }
        1 => {
            let mut b = DEFAULT_MODEL_BYTES.to_vec();
            let cuts = g.int(0..=3usize);
            for _ in 0..cuts {
                if !b.is_empty() {
                    let idx = g.int(0..b.len());
                    b[idx] ^= g.int(1..=255u8);
                }
            }
            if g.bool() && !b.is_empty() {
                let keep = g.int(0..b.len());
                b.truncate(keep);
            }
            b
        }
        _ => {
            let mut p = raw_payload[..raw_payload.len().min(4096)].to_vec();
            if g.bool() {
                let keep = g.int(0..p.len().min(512));
                p.truncate(keep);
            } else {
                let idx = g.int(0..p.len().min(64));
                p[idx] ^= g.int(1..=255u8);
            }
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(&p).unwrap();
            z.finish().unwrap()
        }
    };
    check(&cfg(200), make, |bytes| {
        match LocalRoleModel::from_bytes(&bytes) {
            Ok(m) => m.model_id().starts_with("local/"),
            Err(_) => true,
        }
    })
    .assert_passed();
}

#[test]
fn local_role_model_predictions_are_well_formed() {
    let model = LocalRoleModel::bundled();
    let make = |g: &mut Source| {
        let title = gen_small_text(g);
        let category = if g.bool() {
            Some(gen_small_text(g))
        } else {
            None
        };
        let desc = if g.bool() {
            Some(gen_small_text(g))
        } else {
            None
        };
        (title, category, desc)
    };
    check(&cfg(400), make, |(title, category, desc)| {
        let mut job = dummy_job("test", "1", &title, "Co", desc);
        job.category = category;
        let pred = model.predict(&job);
        let a = &pred.answer;
        let probs_ok = a.model == model.model_id()
            && pred.margin.is_finite()
            && a.confidence.is_finite()
            && (0.0..=1.0).contains(&a.confidence)
            && a.top.len() == 3
            && a.top[0].0 == a.choice
            && (a.top[0].1 - a.confidence).abs() < 1e-12
            && a.top.windows(2).all(|w| w[0].1 >= w[1].1)
            && a.top.iter().map(|(_, p)| *p).sum::<f64>() <= 1.0 + 1e-9;
        let guard_ok =
            a.confidence >= LOCAL_MIN_CONFIDENCE || classify_with(&job, Some(a)) == classify(&job);
        probs_ok && guard_ok
    })
    .assert_passed();
}

#[test]
fn pay_and_money_invariants() {
    const CURRENCIES: &[&str] = &["USD", "EUR", "GBP", "CAD", "ZAR", "JPY", "", "FAKE"];
    const PERIODS: &[Period] = &[Period::Hour, Period::Day, Period::Month, Period::Year];
    let make = |g: &mut Source| {
        let text = gen_small_text(g);
        let cur = CURRENCIES[g.int(0..CURRENCIES.len())].to_string();
        let lo = if g.bool_with(0.8) {
            Some(g.draw(&gens::f64_range(-1000.0..=500_000.0)))
        } else {
            None
        };
        let hi = if g.bool_with(0.8) {
            Some(g.draw(&gens::f64_range(-1000.0..=500_000.0)))
        } else {
            None
        };
        let period = PERIODS[g.int(0..PERIODS.len())];
        (text, cur, lo, hi, period)
    };
    let money_valid = |m: &loker_core::model::Money| {
        let lo_ok = m.min.is_none_or(|v| v.is_finite() && v > 0.0);
        let hi_ok = m.max.is_none_or(|v| v.is_finite() && v > 0.0);
        let pair_ok = match (m.min, m.max) {
            (Some(a), Some(b)) => a <= b && b <= a * 10.0 + 1e-6,
            (None, None) => false,
            _ => true,
        };
        lo_ok && hi_ok && pair_ok && m.currency.len() == 3
    };
    check(&cfg(1000), make, |(text, cur, lo, hi, period)| {
        let text_ok = match pay_from_text(&text) {
            None => true,
            Some(p) => {
                let base_ok = p.base.iter().all(money_valid);
                let usd_ok = match (p.usd_month_min, p.usd_month_max) {
                    (Some(a), Some(b)) => a <= b && (100..=100_000).contains(&a) && b <= 100_000,
                    (Some(a), None) | (None, Some(a)) => (100..=100_000).contains(&a),
                    (None, None) => true,
                };
                base_ok && usd_ok
            }
        };
        let money_ok = match money(lo, hi, Some(&cur), Some(period)) {
            None => true,
            Some(m) => money_valid(&m),
        };
        text_ok && money_ok
    })
    .assert_passed();
}

#[test]
fn experience_and_visa_parsers_hold_invariants() {
    check(&cfg(1000), small_text_gen(), |text| {
        let exp_ok = [experience_from_text(&text), experience_from_field(&text)]
            .into_iter()
            .flatten()
            .all(|e| e.max_years.is_none_or(|max| e.min_years <= max));
        let _ = visa_from_text(&text);
        exp_ok
    })
    .assert_passed();
}

#[test]
fn normalize_and_board_invariants() {
    assert_eq!(
        clean_url("https://example.com/jobs/1 #apply"),
        "https://example.com/jobs/1"
    );
    assert_eq!(
        clean_url("https://example.com/jobs/1 ?utm_source=x"),
        "https://example.com/jobs/1"
    );
    const ATS_ALL: &[Ats] = &[
        Ats::Ashby,
        Ats::Breezy,
        Ats::Greenhouse,
        Ats::Lever,
        Ats::Recruitee,
        Ats::SmartRecruiters,
        Ats::Workable,
    ];
    let make = |g: &mut Source| {
        let url_path = g.draw(&gens::string_len(gens::alphanumeric(), 0..=16));
        let extra = gen_small_text(g);
        let url = if g.bool_with(0.75) {
            format!("https://example.com/{url_path}?utm_source=x&id=1&utm_medium=y#frag")
        } else {
            extra.clone()
        };
        let ats = ATS_ALL[g.int(0..ATS_ALL.len())];
        let slug = g.draw(&gens::string_len(gens::alphanumeric(), 0..=16));
        (url, extra, ats, slug)
    };
    check(&cfg(800), make, |(url, text, ats, slug)| {
        let c1 = clean_url(&url);
        let c2 = clean_url(&c1);
        let url_ok = c1 == c2 && (!c1.starts_with("https://example.com/") || !c1.contains("utm_"));
        let ck = company_key(&text);
        let tk = title_key(&text);
        let keys_ok = company_key(&ck) == ck && title_key(&tk) == tk;
        let board_ok = if valid_slug(&slug) {
            let b = Board { ats, slug };
            let parsed = Board::from_id(&b.to_string());
            let from_key = Board::from_id(&b.key());
            parsed.as_ref() == Some(&b) && from_key.is_some_and(|k| k.key() == b.key())
        } else {
            true
        };
        url_ok && keys_ok && board_ok
    })
    .assert_passed();
}

#[test]
fn fts5_search_never_errors_on_arbitrary_queries() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("loker-props-fts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = rt.block_on(async {
        let s = Store::open(&dir.join("loker.db")).await.unwrap();
        let mut j = dummy_job(
            "wwr",
            "1",
            "Senior Rust Backend Engineer",
            "Acme",
            Some("Build distributed SQLite and FTS5 search systems.".into()),
        );
        j.eligibility = Eligibility {
            workplace: Workplace::Remote,
            elsewhere: Elsewhere::Open,
            ..Eligibility::unknown(Method::Rules)
        }
        .with_scope(Scope::Worldwide);
        s.ingest(Batch {
            source: SourceMeta {
                id: "wwr".into(),
                kind: SourceKind::Aggregator,
                dated_by_age: false,
            },
            jobs: vec![j],
            raw_json: Vec::new(),
            skipped: 0,
            complete_ids: None,
            now: Utc::now(),
            company_logos: false,
        })
        .await
        .unwrap();
        s
    });
    for q in ["rust\0backend", "\0", "\"\0\""] {
        assert!(
            rt.block_on(search_jobs(
                &store,
                SearchParams {
                    q: q.into(),
                    any_word: false,
                    limit: Some(10),
                    ..Default::default()
                },
            ))
            .is_ok()
        );
    }
    let make = |g: &mut Source| (gen_small_text(g), g.bool());
    let report = check(&cfg(250), make, |(q, any_word)| {
        rt.block_on(search_jobs(
            &store,
            SearchParams {
                q,
                any_word,
                limit: Some(10),
                ..Default::default()
            },
        ))
        .is_ok()
    });
    let _ = std::fs::remove_dir_all(&dir);
    report.assert_passed();
}

#[test]
fn real_place_formats_give_only_their_own_country() {
    const PLACES: &[(&str, &str, &str, &str, bool, bool)] = &[
        ("Atlanta", "Georgia", "United States", "US", false, true),
        ("London", "Ontario", "Canada", "CA", true, true),
        ("Dublin", "Ohio", "United States", "US", true, true),
        ("Lagos", "Faro District", "Portugal", "PT", true, false),
        ("Wyoming", "NSW", "Australia", "AU", true, true),
        (
            "New Brunswick",
            "New Jersey",
            "United States",
            "US",
            true,
            true,
        ),
        ("Holland", "MI", "United States", "US", true, true),
        ("Lebanon", "Ohio", "United States", "US", true, false),
        ("Seoul", "Seoul", "Korea, Republic of", "KR", false, false),
        (
            "Pyongyang",
            "",
            "Korea, Democratic People's Republic of",
            "KP",
            false,
            false,
        ),
        (
            "Kinshasa",
            "Kinshasa",
            "Congo (Democratic Republic of the)",
            "CD",
            false,
            false,
        ),
        (
            "Kinshasa",
            "",
            "Congo, Democratic Republic of the",
            "CD",
            false,
            false,
        ),
        (
            "Charlotte Amalie",
            "",
            "Virgin Islands, U.S.",
            "VI",
            false,
            false,
        ),
        (
            "La Paz",
            "",
            "Bolivia, Plurinational State of",
            "BO",
            false,
            false,
        ),
        ("Tbilisi", "Tbilisi", "Georgia", "GE", false, false),
        ("Berlin", "Berlin", "Deutschland", "DE", false, false),
        (
            "Amsterdam",
            "Noord-Holland",
            "Nederland",
            "NL",
            false,
            false,
        ),
        ("Skopje", "", "North Macedonia", "MK", false, false),
        ("Sarajevo", "", "Bosnia & Herzegovina", "BA", false, false),
        ("Bucharest", "", "Romania", "RO", false, false),
        ("Abu Dhabi", "", "UAE", "AE", false, false),
        ("Toronto", "Ontario", "Canada", "CA", false, true),
        ("Portland", "OR", "United States", "US", false, true),
    ];
    let make = |g: &mut Source| {
        let (city, region, country, code, namesake, city_region_ok) =
            PLACES[g.int(0..PLACES.len())];
        let city_lower = city.to_ascii_lowercase();
        let city_is_country_or_sub = to_alpha2(&city_lower).is_some()
            || place_country(&city_lower).is_some_and(|(_, is_city)| !is_city);
        let fmt = g.int(0..8usize);
        let text = match fmt {
            0 if !region.is_empty() => format!("{city}, {region}, {country}"),
            1 if !city_is_country_or_sub => format!("{city}, {country}"),
            2 if !namesake => format!("{country} - {city}"),
            3 if !region.is_empty() => format!("Remote - {city}, {region}, {country}"),
            4 if !city_is_country_or_sub => format!("{city}, {country} (Hybrid)"),
            5 => format!("Anywhere in {country}"),
            6 if city_region_ok => format!("{city}, {region}"),
            7 if !namesake && !city_is_country_or_sub => format!("{city} - {country}"),
            _ if !region.is_empty() => format!("{city}, {region}, {country}"),
            _ => format!("{city}, {country}"),
        };
        let remote = match g.int(0..3u8) {
            0 => None,
            1 => Some(true),
            _ => Some(false),
        };
        (text, remote, code)
    };
    check(&cfg(600), make, |(text, remote, code)| {
        eligibility_from_text(&text, remote).countries == [code]
    })
    .assert_passed();
}

#[test]
fn comma_separated_lists_of_places_keep_every_country() {
    const PLACES: &[(&str, &str, &str, &str)] = &[
        ("Jakarta", "Indonesia", "ID", "ID"),
        ("Kuala Lumpur", "Malaysia", "MY", "MY"),
        ("Bangkok", "Thailand", "TH", "TH"),
        ("Singapore", "Singapore", "SG", "SG"),
        ("Hong Kong", "Hong Kong", "HK", "HK"),
        ("New York", "United States", "US", "US"),
        ("London", "United Kingdom", "UK", "GB"),
        ("London", "United Kingdom", "GB", "GB"),
        ("Paris", "France", "FR", "FR"),
        ("Berlin", "Germany", "DE", "DE"),
        ("Tokyo", "Japan", "JP", "JP"),
        ("Sydney", "Australia", "AU", "AU"),
        ("Toronto", "Canada", "CA", "CA"),
        ("Amsterdam", "Netherlands", "NL", "NL"),
        ("Tbilisi", "Georgia", "GE", "GE"),
    ];
    let make = |g: &mut Source| {
        let count = if g.bool() { 2usize } else { 3usize };
        let mut chosen: Vec<usize> = Vec::with_capacity(count);
        while chosen.len() < count {
            let idx = g.int(0..PLACES.len());
            if !chosen.iter().any(|&c| PLACES[c].3 == PLACES[idx].3) {
                chosen.push(idx);
            }
        }
        let mut items: Vec<(String, u8, &'static str)> = Vec::with_capacity(count);
        for &idx in &chosen {
            let (city, country, code_text, code) = PLACES[idx];
            let form = if city == country || code == "GE" {
                if g.bool() { 2 } else { 3 }
            } else {
                g.int(0..4u8)
            };
            let text = match form {
                0 => city.to_string(),
                1 => format!("{city}, {country}"),
                2 => country.to_string(),
                _ => code_text.to_string(),
            };
            items.push((text, form, code));
        }
        if count == 2
            && items[0].1 == 0
            && matches!(items[1].1, 2 | 3)
            && !matches!(items[1].2, "SG" | "HK")
        {
            if items[1].2 == "GE" {
                items[0].0 = format!("{}, {}", PLACES[chosen[0]].0, PLACES[chosen[0]].1);
                items[0].1 = 1;
            } else {
                items[1].0 = format!("{}, {}", PLACES[chosen[1]].0, PLACES[chosen[1]].1);
                items[1].1 = 1;
            }
        }
        let ambiguous_pair = count == 2
            && ((items[0].2 == "US" && items[1].2 == "GE")
                || (items[1].2 == "US" && items[0].2 == "GE")
                || (items[0].1 == 3 && is_subdivision_of(&items[0].0, items[1].2))
                || (items[1].1 == 3 && is_subdivision_of(&items[1].0, items[0].2)));
        if ambiguous_pair {
            let other = (0..PLACES.len())
                .find(|&i| {
                    !chosen.iter().any(|&c| PLACES[c].3 == PLACES[i].3)
                        && !matches!(PLACES[i].3, "US" | "GE" | "CA" | "DE" | "ID" | "NL")
                })
                .unwrap();
            chosen.push(other);
            items.push((PLACES[other].1.to_string(), 2, PLACES[other].3));
        }
        for k in 0..items.len().saturating_sub(1) {
            if items[k].1 == 0
                && items[k + 1].1 == 3
                && is_subdivision_of(&items[k + 1].0, items[k].2)
            {
                items[k + 1].0 = PLACES[chosen[k + 1]].1.to_string();
                items[k + 1].1 = 2;
            }
            if k + 2 < items.len() && items[k].1 == 0 && matches!(items[k + 2].1, 2 | 3) {
                if items[k + 1].1 == 3 && is_subdivision_of(&items[k + 1].0, items[k + 2].2) {
                    items[k + 1].0 = PLACES[chosen[k + 1]].1.to_string();
                    items[k + 1].1 = 2;
                } else if items[k + 1].1 == 2
                    && state_also_country(&items[k + 1].0.to_ascii_lowercase())
                        == Some(items[k + 2].2)
                {
                    items[k + 1].0 = PLACES[chosen[k + 1]].2.to_string();
                    items[k + 1].1 = 3;
                }
            }
        }
        let body = items
            .iter()
            .map(|(t, _, _)| t.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let text = match g.int(0..3u8) {
            0 => body,
            1 => format!("Remote ({body})"),
            _ => format!("Remote - {body}"),
        };
        let mut want: Vec<&'static str> = items.iter().map(|(_, _, c)| *c).collect();
        want.sort();
        want.dedup();
        (text, want)
    };
    check(&cfg(1000), make, |(text, want)| {
        let got = eligibility_from_text(&text, None).countries;
        got == want
    })
    .assert_passed();
}

#[test]
fn every_iso_name_and_accepted_alias_gives_its_own_code() {
    let mut by_short: std::collections::BTreeMap<String, Vec<&'static str>> =
        std::collections::BTreeMap::new();
    for c in CountryCode::iter() {
        let code = c.alpha2();
        let name = c.name();
        assert_eq!(to_alpha2(code), Some(code), "{code}");
        assert_eq!(to_alpha2(name), Some(code), "{name}");
        let mut forms = vec![name.to_string()];
        if let Some((h, r)) = name.split_once(" (")
            && let Some(q) = r.strip_suffix(')')
        {
            forms.push(format!("{h}, {q}"));
        } else if let Some((h, q)) = name.split_once(',') {
            forms.push(format!("{} ({})", h.trim(), q.trim()));
        }
        for form in forms {
            assert_eq!(to_alpha2(&form), Some(code), "{form}");
            for wrapped in [
                form.clone(),
                format!("{form} (Remote)"),
                format!("Remote ({form})"),
                format!("Remote - {form}"),
                format!("{form} - Remote"),
            ] {
                let e = eligibility_from_text(&wrapped, Some(true));
                assert_eq!(e.countries, [code], "{wrapped}: {e:?}");
                assert_eq!(e.evidence, None, "{wrapped}: {e:?}");
            }
        }
        let short = name
            .split(" (")
            .next()
            .unwrap_or(name)
            .split(',')
            .next()
            .unwrap_or(name)
            .trim()
            .to_lowercase();
        by_short.entry(short).or_default().push(code);
    }
    for (short, codes) in &by_short {
        if codes.len() > 1 {
            let want = match short.as_str() {
                "korea" => Some("KR"),
                "congo" => Some("CG"),
                "virgin islands" => None,
                other => panic!("unexpected colliding ISO short name {other:?}: {codes:?}"),
            };
            assert_eq!(to_alpha2(short), want, "{short:?}: {codes:?}");
        }
    }
    const ALIASES: &[(&str, &str)] = &[
        ("United States", "US"),
        ("USA", "US"),
        ("U.S.", "US"),
        ("U.S.A.", "US"),
        ("United Kingdom", "GB"),
        ("UK", "GB"),
        ("U.K.", "GB"),
        ("Great Britain", "GB"),
        ("Britain", "GB"),
        ("Korea", "KR"),
        ("South Korea", "KR"),
        ("Republic of Korea", "KR"),
        ("Korea, Republic of", "KR"),
        ("Korea, South", "KR"),
        ("North Korea", "KP"),
        ("Congo, The Democratic Republic of the", "CD"),
        ("Democratic Republic of Congo", "CD"),
        ("Congo - Kinshasa", "CD"),
        ("DRC", "CD"),
        ("Congo - Brazzaville", "CG"),
        ("Virgin Islands, U.S.", "VI"),
        ("U.S. Virgin Islands", "VI"),
        ("Virgin Islands, British", "VG"),
        ("British Virgin Islands", "VG"),
        ("North Macedonia", "MK"),
        ("Bosnia", "BA"),
        ("Bosnia & Herzegovina", "BA"),
        ("Vatican City", "VA"),
        ("Holy See (Vatican City State)", "VA"),
        ("Eswatini", "SZ"),
        ("Micronesia, Federated States of", "FM"),
        ("Hong Kong SAR", "HK"),
        ("Hong Kong SAR China", "HK"),
        ("Mainland China", "CN"),
        ("KSA", "SA"),
        ("U.A.E.", "AE"),
        ("Holland", "NL"),
        ("Nederland", "NL"),
        ("Deutschland", "DE"),
        ("España", "ES"),
        ("Italia", "IT"),
        ("Polska", "PL"),
        ("Österreich", "AT"),
        ("Schweiz", "CH"),
        ("Suisse", "CH"),
        ("Belgique", "BE"),
        ("België", "BE"),
        ("Sverige", "SE"),
        ("Danmark", "DK"),
        ("Norge", "NO"),
        ("Suomi", "FI"),
        ("Frankreich", "FR"),
        ("Allemagne", "DE"),
        ("Côte d’Ivoire", "CI"),
        ("México", "MX"),
        ("Turkiye", "TR"),
        ("Curacao", "CW"),
        ("East Timor", "TL"),
        ("Myanmar (Burma)", "MM"),
        ("Burma", "MM"),
    ];
    let iso: Vec<(&'static str, &'static str)> = CountryCode::iter()
        .map(|c| (c.name(), c.alpha2()))
        .collect();
    let make = |g: &mut Source| {
        let (name, code) = if g.bool() {
            iso[g.int(0..iso.len())]
        } else {
            ALIASES[g.int(0..ALIASES.len())]
        };
        let mut s = match g.int(0..3u8) {
            0 => name.to_string(),
            1 => name.to_lowercase(),
            _ => name.to_uppercase(),
        };
        if g.bool_with(0.3) {
            s = format!("  {s}  ");
        }
        (s, code)
    };
    check(&cfg(400), make, |(name, code)| {
        to_alpha2(&name) == Some(code)
    })
    .assert_passed();
}

#[test]
fn cut_short_runs_cover_every_live_board_without_starvation() {
    use loker_core::board::{Ats, Board, BoardCheck};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let make = |g: &mut Source| {
        let n = g.int(1..=16usize);
        let k = g.int(1..=n);
        (n, k)
    };
    let run = std::sync::atomic::AtomicUsize::new(0);
    check(&cfg(25), make, |(n, k)| {
        let id = run.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        rt.block_on(async {
            let dir =
                std::env::temp_dir().join(format!("loker-prop-starve-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let s = Store::open(&dir.join("loker.db")).await.unwrap();
            let boards: Vec<Board> = (0..n)
                .map(|i| Board::new(Ats::Greenhouse, &format!("b{i:02}")).unwrap())
                .collect();
            s.add_boards("file:prop", &boards).await.unwrap();
            for b in &boards {
                let c = BoardCheck::answered(b.slug.clone(), true, Some(1), None);
                s.record_board_check(b, Ok(&c)).await.unwrap();
            }
            let rounds = n.div_ceil(k);
            let mut visited = BTreeSet::new();
            for _ in 0..rounds {
                let due = s.live_boards().await.unwrap();
                for (b, _) in due.into_iter().take(k) {
                    visited.insert(b.key());
                    s.record_board_fetch(&b, Some(1)).await.unwrap();
                }
            }
            s.close().await;
            let _ = std::fs::remove_dir_all(&dir);
            visited.len() == n
        })
    })
    .assert_passed();
}
