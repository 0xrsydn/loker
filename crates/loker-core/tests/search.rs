mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{days, ingest, job, store};
use loker_core::api::{
    GetJobsParams, Hit, SearchParams, Sort, VerdictCounts, View, get_jobs, search_jobs,
};
use loker_core::model::{Elsewhere, Scope, Seniority};
use loker_core::verdict::VerdictKind;

fn params(limit: u32, offset: Option<u32>) -> SearchParams {
    SearchParams {
        q: String::new(),
        country: Some("ID".into()),
        tz: Some(7.0),
        limit: Some(limit),
        offset,
        ..Default::default()
    }
}

#[tokio::test]
async fn eligible_jobs_behind_many_ineligible_ones_are_found() {
    let s = store("buried").await;
    let mut jobs = Vec::new();
    for i in 0..600 {
        let scope = if i % 2 == 0 {
            Scope::Countries
        } else {
            Scope::Onsite
        };
        let mut j = job(
            "jobicy",
            &format!("x{i}"),
            "Co",
            &format!("Role {i}"),
            scope,
            0.8,
        );
        j.eligibility.countries = vec!["US".into()];
        j.posted_at = Some(days(10));
        jobs.push(j);
    }
    for i in 0..5 {
        let mut j = job(
            "jobicy",
            &format!("w{i}"),
            "Co",
            &format!("Remote {i}"),
            Scope::Worldwide,
            0.8,
        );
        j.posted_at = Some(days(1));
        jobs.push(j);
    }
    ingest(&s, "jobicy", &jobs).await;

    let r = search_jobs(&s, params(10, None)).await.unwrap();
    assert_eq!(
        r.count, 5,
        "all five worldwide jobs, despite 600 newer ineligible ones: 300 US-only \
         (dropped in SQL) and 300 on-site (kept by SQL, dropped by the verdict: \
         more than one read)"
    );
    assert_eq!(r.next_offset, None);
}

#[tokio::test]
async fn offset_pages_cover_every_result_once() {
    let s = store("pages").await;
    let jobs: Vec<_> = (0..25)
        .map(|i| {
            let mut j = job(
                "jobicy",
                &format!("w{i}"),
                "Co",
                &format!("Remote {i}"),
                Scope::Worldwide,
                0.8,
            );
            j.posted_at = Some(days(1));
            j
        })
        .collect();
    ingest(&s, "jobicy", &jobs).await;

    let (mut seen, mut offset, mut pages) = (BTreeSet::new(), None, 0);
    loop {
        let r = search_jobs(&s, params(10, offset)).await.unwrap();
        pages += 1;
        for hit in &r.jobs {
            assert!(seen.insert(hit.id().to_string()), "{} repeated", hit.id());
        }
        match r.next_offset {
            Some(n) => offset = Some(n),
            None => break,
        }
    }
    assert_eq!(
        (seen.len(), pages),
        (25, 3),
        "same posted date everywhere, so only the id tiebreak orders them"
    );
}

async fn ranked(s: &loker_core::store::Store, q: &str) -> Vec<String> {
    let p = SearchParams {
        q: q.into(),
        ..Default::default()
    };
    let r = search_jobs(s, p).await.unwrap();
    r.jobs
        .into_iter()
        .map(|h| match h {
            Hit::Full(h) if h.partial => format!("~{}", h.job.title),
            Hit::Full(h) => h.job.title,
            Hit::Compact(c) => c.title,
            Hit::Titles(t) => t.title,
        })
        .collect()
}

#[tokio::test]
async fn ranking() {
    let s = store("ranking").await;
    let with = |id: &str, title: &str, text: &str| {
        let mut j = job("jobicy", id, "Co", title, Scope::Worldwide, 0.8);
        j.description_md = Some(text.into());
        j
    };
    let jobs = [
        with("lead", "Data Engineering Lead", "Own the pipelines."),
        with(
            "rust",
            "Rust Engineer",
            "Build backend services in a small team.",
        ),
        with(
            "platform",
            "Platform Engineer",
            "Rust services. Rust tooling. Some Rust.",
        ),
    ];
    ingest(&s, "jobicy", &jobs).await;

    assert_eq!(
        ranked(&s, "pipeline").await,
        ["Data Engineering Lead"],
        "stemming: \"pipeline\" finds \"pipelines\""
    );
    assert_eq!(
        ranked(&s, "engineer").await.len(),
        3,
        "stemming: \"engineer\" finds \"Engineering\""
    );

    assert_eq!(
        ranked(&s, "rust").await,
        ["Rust Engineer", "Platform Engineer"],
        "a title match outranks the same word repeated in a description"
    );

    assert_eq!(
        ranked(&s, "rust team").await,
        ["Rust Engineer", "~Platform Engineer"],
        "jobs with every word first, then jobs with some, marked partial"
    );
    assert_eq!(
        ranked(&s, "pipelines kotlin").await,
        ["~Data Engineering Lead"]
    );

    let p = SearchParams {
        q: "rust team".into(),
        limit: Some(1),
        view: View::Titles,
        ..Default::default()
    };
    let r = search_jobs(&s, p).await.unwrap();
    assert_eq!(
        (r.count, r.total, r.full_matches),
        (1, 2, 1),
        "`total` counts every match across pages; `fullMatches` those with every word"
    );
    assert!(r.next_offset.is_some());

    let p = |names: &[&str]| SearchParams {
        q: "engineer".into(),
        role: names
            .iter()
            .map(|n| serde_json::from_value(serde_json::json!(n)).unwrap())
            .collect(),
        ..Default::default()
    };
    let count = |r: loker_core::api::SearchResult| r.total;
    assert_eq!(
        count(search_jobs(&s, p(&["data_engineering"])).await.unwrap()),
        1
    );
    assert_eq!(
        count(search_jobs(&s, p(&["data"])).await.unwrap()),
        1,
        "a role filter takes in any level"
    );
    assert_eq!(
        count(search_jobs(&s, p(&["engineering"])).await.unwrap()),
        3,
        "data engineering also sits in engineering; the Rust Engineer is backend \
         (its title names Rust), the Platform Engineer infrastructure"
    );
    assert_eq!(
        count(search_jobs(&s, p(&["design", "founding"])).await.unwrap()),
        0
    );

    for (level, want) in [(Seniority::Lead, 1), (Seniority::Senior, 0)] {
        let p = SearchParams {
            q: "engineer".into(),
            seniority: vec![level],
            ..Default::default()
        };
        assert_eq!(
            search_jobs(&s, p).await.unwrap().count,
            want,
            "a level filter keeps only jobs at those levels: {level:?}"
        );
    }
}

#[tokio::test]
async fn newest_orders_by_date_after_jobs_with_every_word() {
    let s = store("newest").await;
    let jobs: Vec<_> = [
        ("a", "Rust Engineer", Some(1)),
        ("b", "Senior Rust Engineer", Some(29)),
        ("c", "Rust Engineer Rust", None),
        ("d", "Rust Designer", Some(30)),
    ]
    .into_iter()
    .map(|(id, title, day)| {
        let mut j = job("jobicy", id, "Co", title, Scope::Worldwide, 0.8);
        j.posted_at = day.map(days);
        j
    })
    .collect();
    ingest(&s, "jobicy", &jobs).await;
    for (any_word, want) in [
        (
            false,
            [
                "Senior Rust Engineer",
                "Rust Engineer",
                "Rust Engineer Rust",
                "Rust Designer",
            ],
        ),
        (
            true,
            [
                "Rust Designer",
                "Senior Rust Engineer",
                "Rust Engineer",
                "Rust Engineer Rust",
            ],
        ),
    ] {
        for country in [None, Some("ID".to_string())] {
            let p = SearchParams {
                q: "rust engineer".into(),
                any_word,
                country,
                sort: Sort::Newest,
                view: View::Titles,
                ..Default::default()
            };
            let r = search_jobs(&s, p.clone()).await.unwrap();
            let got: Vec<String> = r
                .jobs
                .into_iter()
                .map(|h| match h {
                    Hit::Titles(t) => t.title,
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(got, want, "{p:?}");
        }
    }
}

#[tokio::test]
async fn pages_inside_the_full_matches_read_the_same_from_the_and_query() {
    let s = store("and-fast-path").await;
    let titles = ["Rust Engineer", "Rust Developer", "Platform Engineer"];
    let texts = [
        "Rust services.",
        "Engineer the Rust engine. Rust everywhere.",
        "Some backend work.",
    ];
    let jobs: Vec<_> = (0..36)
        .map(|i| {
            let mut j = job(
                "jobicy",
                &format!("j{i}"),
                &format!("Co{i}"),
                titles[i % 3],
                Scope::Worldwide,
                0.8,
            );
            j.description_md = Some(texts[i / 3 % 3].into());
            j.posted_at = (i % 4 != 0).then(|| days((i % 5) as i64));
            j
        })
        .collect();
    ingest(&s, "jobicy", &jobs).await;

    for sort in [Sort::Relevance, Sort::Newest] {
        let filter = loker_core::store::SearchFilter {
            q: "rust engineer".into(),
            newest: sort == Sort::Newest,
            ..Default::default()
        };
        let (total, full) = s.search_count(&filter).await.unwrap();
        let every = s.search_page(&filter, 100, 0).await.unwrap();
        assert_eq!(every.len() as u32, total);
        assert!(0 < full && full < total, "{full} of {total}");

        for limit in 1..=full {
            for offset in 0..=full - limit {
                let fast = s
                    .search_page_all_words(&filter, limit, offset)
                    .await
                    .unwrap();
                assert_eq!(
                    fast,
                    s.search_page(&filter, limit, offset).await.unwrap(),
                    "{sort:?} limit {limit} offset {offset}"
                );
                assert!(fast.iter().all(|(_, partial)| !partial));
            }
        }

        for limit in [1, 2, 5, 7, total] {
            let mut paged = Vec::new();
            for offset in (0..total + limit).step_by(limit as usize) {
                let p = SearchParams {
                    q: filter.q.clone(),
                    sort,
                    limit: Some(limit),
                    offset: Some(offset),
                    ..Default::default()
                };
                let r = search_jobs(&s, p).await.unwrap();
                assert_eq!((r.total, r.full_matches), (total, full));
                paged.extend(r.jobs.into_iter().map(|h| match h {
                    Hit::Full(h) => (h.job.id, h.partial),
                    _ => unreachable!(),
                }));
            }
            assert_eq!(paged, every, "{sort:?} limit {limit}");
        }
    }
}

#[tokio::test]
async fn experience_filter_keeps_jobs_that_state_no_years() {
    let s = store("experience").await;
    let mut jobs = Vec::new();
    for (id, desc) in [
        ("a", Some("- 2+ years of experience with Go")),
        ("b", Some("- 7+ years of experience with Go")),
        ("c", Some("Strong Go skills.")),
        ("d", None),
    ] {
        let mut j = job(
            "jobicy",
            id,
            "Co",
            &format!("Go Engineer {id}"),
            Scope::Worldwide,
            0.8,
        );
        j.description_md = desc.map(str::to_string);
        jobs.push(j);
    }
    jobs[3].experience = loker_core::experience_text::experience_from_field("Any (new grads ok)");
    ingest(&s, "jobicy", &jobs).await;
    let titles = |years: Option<u8>| {
        let s = &s;
        async move {
            let r = search_jobs(
                s,
                SearchParams {
                    experience_years: years,
                    view: View::Compact,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let mut got: Vec<(String, Option<u8>)> = r
                .jobs
                .iter()
                .map(|h| match h {
                    Hit::Compact(c) => (c.title.clone(), c.min_years),
                    _ => unreachable!(),
                })
                .collect();
            got.sort();
            got
        }
    };
    let all = titles(None).await;
    assert_eq!(
        all.iter().map(|(_, y)| *y).collect::<Vec<_>>(),
        [Some(2), Some(7), None, Some(0)]
    );
    let three: Vec<String> = titles(Some(3)).await.into_iter().map(|(t, _)| t).collect();
    assert_eq!(three, ["Go Engineer a", "Go Engineer c", "Go Engineer d"]);
}

#[tokio::test]
async fn posted_within_keeps_recent_jobs_and_drops_undated_ones() {
    let s = store("posted").await;
    let now = chrono::Utc::now();
    let jobs: Vec<_> = [("new", Some(5)), ("old", Some(400)), ("undated", None)]
        .into_iter()
        .map(|(id, age)| {
            let mut j = job(
                "jobicy",
                id,
                "Co",
                &format!("Engineer {id}"),
                Scope::Worldwide,
                0.8,
            );
            j.posted_at = age.map(|d| now - chrono::Duration::days(d));
            j
        })
        .collect();
    ingest(&s, "jobicy", &jobs).await;
    let titles = |within: Option<u32>| {
        let s = &s;
        async move {
            let r = search_jobs(
                s,
                SearchParams {
                    posted_within_days: within,
                    view: View::Titles,
                    ..Default::default()
                },
            )
            .await?;
            let mut got: Vec<String> = r
                .jobs
                .iter()
                .map(|h| match h {
                    Hit::Titles(t) => t.title.clone(),
                    _ => unreachable!(),
                })
                .collect();
            got.sort();
            Ok::<_, loker_core::api::Error>(got)
        }
    };
    assert_eq!(titles(None).await.unwrap().len(), 3);
    assert_eq!(titles(Some(30)).await.unwrap(), ["Engineer new"]);
    assert_eq!(
        titles(Some(730)).await.unwrap(),
        ["Engineer new", "Engineer old"]
    );
    assert_eq!(
        titles(Some(36_500)).await.unwrap(),
        ["Engineer new", "Engineer old"]
    );
    assert!(titles(Some(0)).await.is_err());
    assert!(titles(Some(3_000_000)).await.is_err());
    assert!(titles(Some(u32::MAX)).await.is_err());
}

#[tokio::test]
async fn largest_offset_returns_an_empty_page() {
    let s = store("large-offset").await;
    let jobs: Vec<_> = (0..25)
        .map(|i| {
            let mut j = job(
                "jobicy",
                &format!("j{i}"),
                "Co",
                &format!("Engineer {i}"),
                Scope::Worldwide,
                0.8,
            );
            j.posted_at = Some(days(1));
            j
        })
        .collect();
    ingest(&s, "jobicy", &jobs).await;
    for p in [
        params(20, Some(u32::MAX)),
        SearchParams {
            limit: Some(20),
            offset: Some(u32::MAX),
            ..Default::default()
        },
    ] {
        let r = search_jobs(&s, p).await.unwrap();
        assert_eq!(r.total, 25);
        assert_eq!(r.count, 0);
        assert_eq!(r.next_offset, None);
    }
}

#[tokio::test]
async fn a_country_list_drops_only_jobs_that_exclude_everyone_else() {
    let s = store("elsewhere").await;
    let jobs: Vec<_> = [
        ("excluded", Elsewhere::Excluded),
        ("not_stated", Elsewhere::NotStated),
        ("open", Elsewhere::Open),
    ]
    .into_iter()
    .map(|(id, elsewhere)| {
        let mut j = job(
            "workable",
            id,
            "Co",
            &format!("Engineer {id}"),
            Scope::Countries,
            0.8,
        );
        j.eligibility.countries = vec!["US".into()];
        j.eligibility.elsewhere = elsewhere;
        j
    })
    .collect();
    ingest(&s, "workable", &jobs).await;

    for q in ["", "engineer"] {
        let p = SearchParams {
            q: q.into(),
            view: View::Titles,
            ..params(10, None)
        };
        let found: BTreeSet<_> = search_jobs(&s, p)
            .await
            .unwrap()
            .jobs
            .into_iter()
            .map(|h| match h {
                Hit::Titles(t) => (t.title, t.verdict),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            found,
            BTreeSet::from([
                ("Engineer not_stated".into(), Some(VerdictKind::Unknown)),
                ("Engineer open".into(), Some(VerdictKind::Maybe)),
            ]),
            "q={q:?}: a US list stops a viewer in ID only when it excludes everyone else"
        );
    }
}

#[tokio::test]
async fn accepted_onsite_cities_make_office_jobs_yes() {
    let s = store("onsite-accept").await;
    let office = |id: &str, title: &str, scope: Scope, city: &str| {
        let mut j = job("jobicy", id, "Co", title, scope, 0.8);
        j.eligibility.onsite_city = Some(city.into());
        j.eligibility.countries = vec!["ID".into()];
        j
    };
    let jobs = [
        office("onsite", "Onsite Engineer", Scope::Onsite, "Jakarta"),
        office("hybrid", "Hybrid Engineer", Scope::Hybrid, "Bandung"),
        job(
            "jobicy",
            "remote",
            "Co",
            "Remote Engineer",
            Scope::Worldwide,
            0.8,
        ),
    ];
    ingest(&s, "jobicy", &jobs).await;

    let found = |r: loker_core::api::SearchResult| {
        r.jobs
            .into_iter()
            .map(|h| match h {
                Hit::Titles(t) => (t.title, t.verdict),
                _ => unreachable!(),
            })
            .collect::<BTreeSet<_>>()
    };
    let p = |cities: &[&str]| SearchParams {
        country: Some("ID".into()),
        accept_onsite_in: cities.iter().map(|c| c.to_string()).collect(),
        view: View::Titles,
        ..Default::default()
    };

    assert_eq!(
        found(search_jobs(&s, p(&[" jakarta ", "  "])).await.unwrap()),
        BTreeSet::from([
            ("Onsite Engineer".into(), Some(VerdictKind::Yes)),
            ("Remote Engineer".into(), Some(VerdictKind::Yes)),
        ]),
        "an accepted on-site city is yes (with whitespace trimmed) and its hybrid neighbor is no"
    );
    assert_eq!(
        found(search_jobs(&s, p(&["BANDUNG"])).await.unwrap()),
        BTreeSet::from([
            ("Hybrid Engineer".into(), Some(VerdictKind::Yes)),
            ("Remote Engineer".into(), Some(VerdictKind::Yes)),
        ]),
        "cities match case-insensitively for hybrid jobs too"
    );
    assert_eq!(
        found(search_jobs(&s, p(&[])).await.unwrap()),
        BTreeSet::from([("Remote Engineer".into(), Some(VerdictKind::Yes))]),
        "without accepted cities, on-site and hybrid jobs stay dropped"
    );

    let all = search_jobs(&s, SearchParams::default()).await.unwrap();
    let ids: Vec<String> = all.jobs.iter().map(|h| h.id().to_string()).collect();
    let got = get_jobs(
        &s,
        GetJobsParams {
            ids: ids.clone(),
            country: Some("ID".into()),
            tz: None,
            accept_onsite_in: vec!["jakarta".into()],
        },
    )
    .await
    .unwrap();
    let kinds: BTreeMap<String, Option<VerdictKind>> = got
        .jobs
        .into_iter()
        .map(|h| (h.job.title, h.eligible.map(|v| v.kind)))
        .collect();
    assert_eq!(
        kinds,
        BTreeMap::from([
            ("Onsite Engineer".to_string(), Some(VerdictKind::Yes)),
            ("Hybrid Engineer".to_string(), Some(VerdictKind::No)),
            ("Remote Engineer".to_string(), Some(VerdictKind::Yes)),
        ]),
        "get_jobs keeps the mismatched city with a no verdict"
    );

    match search_jobs(
        &s,
        SearchParams {
            accept_onsite_in: vec!["Jakarta".into()],
            ..Default::default()
        },
    )
    .await
    {
        Err(loker_core::api::Error::Invalid(m)) => assert!(m.contains("acceptOnsiteIn")),
        other => panic!("{other:?}"),
    }
    match get_jobs(
        &s,
        GetJobsParams {
            ids,
            country: None,
            tz: None,
            accept_onsite_in: vec!["Jakarta".into()],
        },
    )
    .await
    {
        Err(loker_core::api::Error::Invalid(m)) => assert!(m.contains("acceptOnsiteIn")),
        other => panic!("{other:?}"),
    }
}

fn varied_jobs(n: usize) -> Vec<loker_core::model::NewJob> {
    use loker_core::model::{Elsewhere, TzStrength, TzWindow, Workplace};
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move |m: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % m as u64) as usize
    };
    let titles = [
        "Senior Backend Engineer",
        "Junior Data Analyst",
        "Staff Machine Learning Engineer",
        "Account Executive",
        "Engineering Intern",
        "Forward Deployed Engineer",
        "Product Designer",
        "Lead Data Engineer",
    ];
    let texts = [
        None,
        Some("We need 3+ years of experience with Go."),
        Some("At least 7 years of experience building data systems."),
        Some("We sponsor visas. 2+ years of experience required."),
    ];
    let now = chrono::Utc::now();
    (0..n)
        .map(|i| {
            let mut j = job(
                "jobicy",
                &format!("p{i}"),
                ["Acme", "Globex", "Initech"][next(3)],
                &format!("{} {i}", titles[next(titles.len())]),
                Scope::Unknown,
                0.8,
            );
            let e = &mut j.eligibility;
            e.workplace = [
                Workplace::Remote,
                Workplace::Hybrid,
                Workplace::Onsite,
                Workplace::Unknown,
            ][next(4)];
            if matches!(e.workplace, Workplace::Onsite | Workplace::Hybrid) {
                e.onsite_city =
                    [None, Some("Jakarta Selatan"), Some("Bandung")][next(3)].map(str::to_string);
            }
            e.elsewhere = [Elsewhere::Excluded, Elsewhere::NotStated, Elsewhere::Open][next(3)];
            e.countries = ["US", "ID", "DE", "BR"]
                .iter()
                .filter(|_| next(3) == 0)
                .map(|c| c.to_string())
                .collect();
            e.regions = ["Europe", "APAC", "Atlantis", "LATAM"]
                .iter()
                .filter(|_| next(4) == 0)
                .map(|r| r.to_string())
                .collect();
            e.tz = (next(3) == 0).then(|| TzWindow {
                from: [-8.0, 0.0, 5.0][next(3)],
                to: [2.0, 9.0, 12.0][next(3)],
                strength: if next(2) == 0 {
                    TzStrength::Required
                } else {
                    TzStrength::Preferred
                },
            });
            j.description_md = texts[next(texts.len())].map(str::to_string);
            j.posted_at = [None, Some(2), Some(40), Some(400)][next(4)]
                .map(|d| now - chrono::Duration::days(d));
            j
        })
        .collect()
}

async fn every_hit(
    s: &loker_core::store::Store,
    p: &SearchParams,
) -> (u32, Option<VerdictCounts>, Vec<String>) {
    let mut ids = Vec::new();
    let mut offset = 0;
    loop {
        let r = search_jobs(
            s,
            SearchParams {
                limit: Some(100),
                offset: Some(offset),
                view: View::Titles,
                ..p.clone()
            },
        )
        .await
        .unwrap();
        ids.extend(r.jobs.iter().map(|h| h.id().to_string()));
        match r.next_offset {
            Some(o) => offset = o,
            None => return (r.total, r.verdicts, ids),
        }
    }
}

#[tokio::test]
async fn sql_filters_keep_exactly_the_jobs_the_rules_keep() {
    use loker_core::api::MinVerdict;
    use loker_core::role::{Modifier, Role, RoleFilter};
    use loker_core::verdict::{Viewer, eligible_for};
    let s = store("parity").await;
    ingest(&s, "jobicy", &varied_jobs(300)).await;
    let jobs: std::collections::HashMap<String, loker_core::model::Job> = {
        let (_, _, ids) = every_hit(&s, &SearchParams::default()).await;
        assert_eq!(ids.len(), 300);
        s.get(&ids)
            .await
            .unwrap()
            .into_iter()
            .map(|j| (j.id.clone(), j))
            .collect()
    };
    let mut seed: u64 = 7;
    let mut next = move |m: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 33) % m as u64) as usize
    };
    let mut narrowed = 0;
    let mut by_query: std::collections::HashMap<(String, bool), Vec<String>> = Default::default();
    for _ in 0..100 {
        let country = [None, Some("ID"), Some("DE"), Some("US"), Some("BR")][next(5)];
        let accept_onsite_in: Vec<String> = country
            .map(|_| {
                [
                    vec![],
                    vec!["Jakarta Selatan"],
                    vec!["bandung", "Jakarta Selatan"],
                ][next(3)]
                .iter()
                .map(|c| c.to_string())
                .collect()
            })
            .unwrap_or_default();
        let p = SearchParams {
            q: ["", "engineer", "data analyst", "designer intern"][next(4)].into(),
            any_word: next(4) == 0,
            country: country.map(str::to_string),
            accept_onsite_in: accept_onsite_in.clone(),
            tz: country.and([None, Some(7.0), Some(-5.0)][next(3)]),
            min_verdict: country
                .and([None, Some(MinVerdict::Maybe), Some(MinVerdict::Yes)][next(3)]),
            seniority: [
                vec![],
                vec![Seniority::Senior],
                vec![Seniority::Junior, Seniority::Intern],
            ][next(3)]
            .clone(),
            experience_years: [None, Some(3)][next(2)],
            posted_within_days: [None, Some(30), Some(365)][next(3)],
            role: [
                vec![],
                vec![RoleFilter::Role(Role::Engineering)],
                vec![
                    RoleFilter::Role(Role::Data),
                    RoleFilter::Modifier(Modifier::ForwardDeployed),
                ],
            ][next(3)]
            .clone(),
            ..Default::default()
        };
        let key = (p.q.clone(), p.any_word);
        if !by_query.contains_key(&key) {
            let (_, _, ids) = every_hit(
                &s,
                &SearchParams {
                    q: p.q.clone(),
                    any_word: p.any_word,
                    ..Default::default()
                },
            )
            .await;
            by_query.insert(key.clone(), ids);
        }
        let matching = by_query[&key].clone();
        let viewer = p.country.as_ref().map(|c| Viewer {
            country: c.clone(),
            tz: p.tz,
            accept_onsite_in: accept_onsite_in.clone(),
        });
        let worst = match p.min_verdict {
            Some(MinVerdict::Yes) => VerdictKind::Yes,
            Some(MinVerdict::Maybe) => VerdictKind::Maybe,
            None => VerdictKind::Unknown,
        };
        let after = p
            .posted_within_days
            .map(|d| chrono::Utc::now() - chrono::Duration::days(i64::from(d)));
        let matched = matching.len();
        let filtered: Vec<String> = matching
            .into_iter()
            .filter(|id| {
                let j = &jobs[id];
                (p.role.is_empty() || j.role.as_ref().is_some_and(|r| r.matches(&p.role)))
                    && (p.seniority.is_empty()
                        || j.seniority.is_some_and(|l| p.seniority.contains(&l)))
                    && p.experience_years
                        .zip(j.experience.as_ref())
                        .is_none_or(|(y, e)| e.min_years <= y)
                    && after.is_none_or(|a| j.posted_at.is_some_and(|t| t >= a))
            })
            .collect();
        let kind = |id: &String| {
            viewer
                .as_ref()
                .map(|v| eligible_for(&jobs[id].eligibility, v).kind)
        };
        let expected: Vec<String> = filtered
            .iter()
            .filter(|id| kind(id).is_none_or(|k| k <= worst))
            .cloned()
            .collect();
        let counts = viewer.as_ref().map(|_| {
            let n = |want| filtered.iter().filter(|id| kind(id) == Some(want)).count() as u32;
            VerdictCounts {
                yes: n(VerdictKind::Yes),
                maybe: n(VerdictKind::Maybe),
                unknown: n(VerdictKind::Unknown),
            }
        });
        let (total, verdicts, got) = every_hit(&s, &p).await;
        assert_eq!(got, expected, "{p:?}");
        assert_eq!(total as usize, expected.len(), "{p:?}");
        assert_eq!(verdicts, counts, "{p:?}");
        narrowed += usize::from(!expected.is_empty() && expected.len() < matched);
    }
    assert!(
        narrowed >= 30,
        "only {narrowed} searches were narrowed by a filter"
    );
}

#[tokio::test]
async fn rows_derived_by_older_rules_are_derived_again_on_open() {
    let s = store("restamp").await;
    let mut j = job(
        "jobicy",
        "r1",
        "Co",
        "Senior Go Engineer",
        Scope::Worldwide,
        0.8,
    );
    j.description_md = Some("- 5+ years of experience with Go".into());
    ingest(&s, "jobicy", &[j]).await;
    drop(s);
    let path = std::env::temp_dir()
        .join(format!("loker-test-{}-restamp", std::process::id()))
        .join("loker.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    sqlx::query("UPDATE canonical_jobs SET derived_stamp = 0, seniority = NULL, min_years = NULL, experience = NULL")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let s = loker_core::store::Store::open(&path).await.unwrap();
    let r = search_jobs(
        &s,
        SearchParams {
            seniority: vec![Seniority::Senior],
            experience_years: Some(4),
            view: View::Compact,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(r.total, 0);
    let r = search_jobs(
        &s,
        SearchParams {
            seniority: vec![Seniority::Senior],
            view: View::Compact,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    match &r.jobs[..] {
        [Hit::Compact(c)] => assert_eq!(c.min_years, Some(5)),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn any_posted_within_or_offset_keeps_every_dated_job_without_panicking() {
    let s = store("huge-window").await;
    let mut dated = job("jobicy", "p1", "Co", "Dated Role", Scope::Worldwide, 0.8);
    dated.posted_at = Some(days(-400));
    let undated = job("jobicy", "p2", "Co", "Undated Role", Scope::Worldwide, 0.8);
    ingest(&s, "jobicy", &[dated, undated]).await;
    let r = search_jobs(
        &s,
        SearchParams {
            posted_within_days: Some(3_650),
            view: View::Compact,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(r.total, 1, "postedWithinDays 3650");
    for within in [3_000_000, 100_000_000, u32::MAX] {
        assert!(
            matches!(
                search_jobs(
                    &s,
                    SearchParams {
                        posted_within_days: Some(within),
                        view: View::Compact,
                        ..Default::default()
                    },
                )
                .await,
                Err(loker_core::api::Error::Invalid(_))
            ),
            "postedWithinDays {within}"
        );
    }
    let r = search_jobs(
        &s,
        SearchParams {
            offset: Some(u32::MAX),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!((r.total, r.count, r.next_offset), (2, 0, None));
}
