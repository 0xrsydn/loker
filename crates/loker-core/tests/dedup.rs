mod common;

use std::collections::BTreeSet;

use common::{clusters, ingest, job, store};
use loker_core::model::Scope;

#[tokio::test]
async fn merge_is_order_independent_and_idempotent() {
    let him = [
        job(
            "himalayas",
            "h1",
            "Clera",
            "Expert Talent Pool, Physical AI",
            Scope::Worldwide,
            0.95,
        ),
        job(
            "himalayas",
            "h2",
            "Clera",
            "Data Operations Associate",
            Scope::Worldwide,
            0.95,
        ),
    ];
    let ats = [
        job(
            "ashby:clera",
            "a1",
            "clera",
            "Expert Talent Pool Physical AI",
            Scope::Onsite,
            0.85,
        ),
        job(
            "ashby:clera",
            "a2",
            "clera",
            "Research Engineer",
            Scope::Onsite,
            0.85,
        ),
    ];
    let rok = [job(
        "remoteok",
        "r1",
        "Clera",
        "Expert Talent Pool Physical AI",
        Scope::Unknown,
        0.3,
    )];

    let forward = store("forward").await;
    ingest(&forward, "himalayas", &him).await;
    ingest(&forward, "ashby:clera", &ats).await;
    let last = ingest(&forward, "remoteok", &rok).await;
    assert_eq!(last.merged, 1);

    let backward = store("backward").await;
    ingest(&backward, "remoteok", &rok).await;
    ingest(&backward, "ashby:clera", &ats).await;
    ingest(&backward, "himalayas", &him).await;

    let (f, b) = (clusters(&forward).await, clusters(&backward).await);
    assert_eq!(f, b, "dedup must not depend on ingest order");
    assert_eq!(
        f.len(),
        3,
        "three listings of one role, each spelled as its source spells it, become one job: {f:#?}"
    );

    for s in [&forward, &backward] {
        let merged = s.search("expert", None, 10, 0).await.unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(
            merged[0].url, "https://ashby:clera.example/a1",
            "the employer board supplies identity"
        );
        assert_eq!(
            merged[0].eligibility.scope(),
            Scope::Worldwide,
            "the most confident source supplies eligibility"
        );
    }

    let again = ingest(&forward, "himalayas", &him).await;
    assert_eq!((again.new, again.updated, again.unchanged), (0, 0, 2));
}

#[tokio::test]
async fn same_source_duplicates_block_the_merge() {
    let gh = [
        job(
            "greenhouse:binance",
            "g1",
            "Binance",
            "Legal Project Manager",
            Scope::Unknown,
            0.3,
        ),
        job(
            "greenhouse:binance",
            "g2",
            "Binance",
            "Legal Project Manager",
            Scope::Unknown,
            0.3,
        ),
    ];
    let him = [job(
        "himalayas",
        "h1",
        "Binance",
        "Legal Project Manager",
        Scope::Worldwide,
        0.95,
    )];
    let rok = [job(
        "remoteok",
        "r1",
        "Binance",
        "Legal Project Manager",
        Scope::Unknown,
        0.3,
    )];

    let mut seen = BTreeSet::new();
    for (i, order) in [["h", "r", "g"], ["g", "h", "r"], ["r", "g", "h"]]
        .iter()
        .enumerate()
    {
        let s = store(&format!("blocked{i}")).await;
        for o in order {
            match *o {
                "h" => ingest(&s, "himalayas", &him).await,
                "r" => ingest(&s, "remoteok", &rok).await,
                _ => ingest(&s, "greenhouse:binance", &gh).await,
            };
        }
        let c = clusters(&s).await;
        assert_eq!(
            c.len(),
            4,
            "Binance posts one title per city, so no aggregator copy can be matched \
             to either: order {order:?}: {c:#?}"
        );
        seen.insert(c);
    }
    assert_eq!(seen.len(), 1, "every order gives the same answer");
}

#[tokio::test]
async fn retitled_job_leaves_its_cluster() {
    let s = store("retitle").await;
    ingest(
        &s,
        "himalayas",
        &[job(
            "himalayas",
            "h1",
            "Acme",
            "Backend Engineer",
            Scope::Worldwide,
            0.95,
        )],
    )
    .await;
    ingest(
        &s,
        "jobicy",
        &[job(
            "jobicy",
            "j1",
            "Acme Inc.",
            "Backend Engineer",
            Scope::Worldwide,
            0.8,
        )],
    )
    .await;
    assert_eq!(clusters(&s).await.len(), 1);

    let st = ingest(
        &s,
        "jobicy",
        &[job(
            "jobicy",
            "j1",
            "Acme Inc.",
            "Platform Engineer",
            Scope::Worldwide,
            0.8,
        )],
    )
    .await;
    assert_eq!(st.updated, 1);
    assert_eq!(clusters(&s).await.len(), 2);
}

#[test]
fn places_beat_worldwide_in_a_merge() {
    use loker_core::dedup::{Linked, resolve};
    use loker_core::model::SourceKind;
    let mut canada = job("jobicy", "j1", "Acme", "Dev", Scope::Countries, 0.75);
    canada.eligibility.countries = vec!["CA".into()];
    let anywhere = job("weworkremotely", "w1", "Acme", "Dev", Scope::Worldwide, 0.8);
    let linked = |j: loker_core::model::NewJob| Linked {
        kind: SourceKind::Aggregator,
        source_id: j.source_id.clone(),
        source_job_id: j.source_job_id.clone(),
        job: Some(j),
        live: true,
    };
    let e = resolve(vec![linked(anywhere), linked(canada)])
        .unwrap()
        .job
        .eligibility;
    assert_eq!(
        (e.scope(), e.countries),
        (Scope::Countries, vec!["CA".to_string()]),
        "the narrower statement wins, whichever is more confident"
    );
}

#[test]
fn gone_listing_still_supplies_the_earliest_posted_at() {
    use common::days;
    use loker_core::dedup::{Linked, resolve};
    use loker_core::model::SourceKind;

    let mut gone = job(
        "greenhouse:acme",
        "g1",
        "Acme",
        "Dev",
        Scope::Worldwide,
        0.9,
    );
    gone.posted_at = Some(days(1));
    let mut live_later = job("weworkremotely", "w1", "Acme", "Dev", Scope::Worldwide, 0.8);
    live_later.posted_at = Some(days(8));
    let live_undated = job("jobicy", "j1", "Acme", "Dev", Scope::Worldwide, 0.8);

    let mk = |kind: SourceKind, j: loker_core::model::NewJob, live: bool| Linked {
        kind,
        source_id: j.source_id.clone(),
        source_job_id: j.source_job_id.clone(),
        job: Some(j),
        live,
    };

    let r = resolve(vec![
        mk(SourceKind::Employer, gone.clone(), false),
        mk(SourceKind::Aggregator, live_later, true),
    ])
    .unwrap();
    assert!(r.active);
    assert_eq!(r.job.source_id, "weworkremotely");
    assert_eq!(r.job.posted_at, Some(days(1)));

    let r_undated = resolve(vec![
        mk(SourceKind::Employer, gone, false),
        mk(SourceKind::Aggregator, live_undated, true),
    ])
    .unwrap();
    assert!(r_undated.active);
    assert_eq!(r_undated.job.posted_at, Some(days(1)));
}

#[tokio::test]
async fn jobs_merged_by_older_rules_are_merged_again_on_open() {
    let s = store("remerge").await;
    let mut canada = job("jobicy", "j1", "Acme", "Dev", Scope::Countries, 0.75);
    canada.eligibility.countries = vec!["CA".into()];
    let anywhere = job("weworkremotely", "w1", "Acme", "Dev", Scope::Worldwide, 0.8);
    ingest(&s, "jobicy", &[canada]).await;
    ingest(&s, "weworkremotely", &[anywhere]).await;
    drop(s);
    let path = std::env::temp_dir()
        .join(format!("loker-test-{}-remerge", std::process::id()))
        .join("loker.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE canonical_jobs SET merge_stamp = 0, content_hash = 'older rules',
           job = json_set(job, '$.eligibility', json((SELECT json_extract(job, '$.eligibility')
             FROM source_jobs WHERE source_id = 'weworkremotely'))),
           eligibility = (SELECT json_extract(job, '$.eligibility') FROM source_jobs WHERE source_id = 'weworkremotely'),
           scope = 'worldwide'",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let s = loker_core::store::Store::open(&path).await.unwrap();
    let jobs = s.search("dev", None, 10, 0).await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        (
            jobs[0].eligibility.scope(),
            jobs[0].eligibility.countries.clone()
        ),
        (Scope::Countries, vec!["CA".to_string()]),
        "a job stored by an older merge takes the current rule without a new ingest"
    );
}

#[test]
fn cluster_rules() {
    use loker_core::dedup::{Member, Plan, cluster};
    let m = |source: &str, id: &str, canonical: &str| Member {
        source_id: source.into(),
        source_job_id: id.into(),
        canonical_id: canonical.into(),
    };
    let key = ("acme".to_string(), "backend engineer".to_string());
    let no_company = (String::new(), "backend engineer".to_string());
    let merge = |into: &str, moves: &[usize]| Plan::Merge {
        into: into.into(),
        moves: moves.to_vec(),
    };
    let cases = [
        (
            "one listing",
            &key,
            vec![m("himalayas", "h1", "j_a")],
            Plan::Keep,
        ),
        (
            "empty key never merges",
            &no_company,
            vec![m("himalayas", "h1", "j_a"), m("jobicy", "j1", "j_b")],
            Plan::Keep,
        ),
        (
            "one source repeating a title is not ambiguous",
            &key,
            vec![
                m("greenhouse:acme", "g1", "j_a"),
                m("greenhouse:acme", "g2", "j_b"),
            ],
            Plan::Keep,
        ),
        (
            "one per source merges onto the oldest canonical job",
            &key,
            vec![
                m("himalayas", "h1", "j_a"),
                m("jobicy", "j1", "j_b"),
                m("remoteok", "r1", "j_a"),
            ],
            merge("j_a", &[1]),
        ),
        (
            "already merged: nothing moves",
            &key,
            vec![m("himalayas", "h1", "j_a"), m("jobicy", "j1", "j_a")],
            merge("j_a", &[]),
        ),
        (
            "a repeated source splits everyone sharing a canonical job",
            &key,
            vec![
                m("himalayas", "h1", "j_a"),
                m("greenhouse:acme", "g1", "j_a"),
                m("greenhouse:acme", "g2", "j_b"),
                m("remoteok", "r1", "j_a"),
            ],
            Plan::Split { evict: vec![1, 3] },
        ),
    ];
    for (name, key, members, want) in cases {
        assert_eq!(cluster(key, &members), want, "{name}");
    }
}
