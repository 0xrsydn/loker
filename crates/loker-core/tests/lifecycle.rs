mod common;

use common::{closed_jobs, clusters, days, ingest, ingest_at, job, store, t0};
use loker_core::model::Scope;

fn board(ids: &[&str]) -> Vec<loker_core::model::NewJob> {
    ids.iter()
        .map(|id| {
            job(
                "ashby:acme",
                id,
                "acme",
                &format!("Role {id}"),
                Scope::Worldwide,
                0.9,
            )
        })
        .collect()
}

#[tokio::test]
async fn complete_fetch_closes_missing_listings_and_reopens_them() {
    let s = store("absent").await;
    ingest_at(&s, "ashby:acme", &board(&["a1", "a2", "a3"]), t0(), true).await;

    let st = ingest_at(&s, "ashby:acme", &board(&["a1", "a2"]), days(1), true).await;
    assert_eq!((st.closed, st.held), (1, 0));
    assert_eq!(clusters(&s).await.len(), 2);
    assert_eq!(closed_jobs(&s).await, 1);

    let st = ingest_at(&s, "ashby:acme", &board(&["a1", "a2", "a3"]), days(2), true).await;
    assert_eq!((st.reopened, st.closed), (1, 0));
    assert_eq!(clusters(&s).await.len(), 3);
    assert_eq!(closed_jobs(&s).await, 0);
}

#[tokio::test]
async fn truncated_fetch_closes_nothing() {
    let s = store("truncated").await;
    ingest_at(
        &s,
        "ashby:acme",
        &board(&["a1", "a2", "a3", "a4"]),
        t0(),
        true,
    )
    .await;

    let st = ingest_at(&s, "ashby:acme", &board(&["a1"]), days(1), true).await;
    assert_eq!((st.closed, st.held), (0, 3));
    let st = ingest_at(&s, "ashby:acme", &[], days(1), true).await;
    assert_eq!((st.closed, st.held), (0, 4));
    assert_eq!(clusters(&s).await.len(), 4);
}

#[tokio::test]
async fn closing_a_duplicate_unblocks_the_merge_in_any_order() {
    let gh = |ids: &[&str]| -> Vec<_> {
        ids.iter()
            .map(|id| {
                job(
                    "greenhouse:binance",
                    id,
                    "Binance",
                    "Legal Project Manager",
                    Scope::Unknown,
                    0.3,
                )
            })
            .collect()
    };
    let him = [job(
        "himalayas",
        "h1",
        "Binance",
        "Legal Project Manager",
        Scope::Worldwide,
        0.95,
    )];

    let early = store("unblock-early").await;
    ingest(&early, "himalayas", &him).await;
    ingest_at(&early, "greenhouse:binance", &gh(&["g1", "g2"]), t0(), true).await;
    assert_eq!(
        clusters(&early).await.len(),
        3,
        "two postings of one title block the merge"
    );
    ingest_at(&early, "greenhouse:binance", &gh(&["g1"]), days(1), true).await;

    let late = store("unblock-late").await;
    ingest_at(&late, "greenhouse:binance", &gh(&["g1", "g2"]), t0(), true).await;
    ingest_at(&late, "greenhouse:binance", &gh(&["g1"]), days(1), true).await;
    ingest_at(&late, "himalayas", &him, days(1), false).await;

    let (e, l) = (clusters(&early).await, clusters(&late).await);
    assert_eq!(e, l, "active jobs must not depend on order");
    assert_eq!(
        e.len(),
        1,
        "the remaining posting merges with the aggregator copy: {e:#?}"
    );
    assert_eq!(
        (closed_jobs(&early).await, closed_jobs(&late).await),
        (1, 1)
    );
}

#[tokio::test]
async fn expiry_and_staleness_close_listings() {
    let s = store("expiry").await;
    let mut expiring = job(
        "himalayas",
        "h1",
        "Acme",
        "Designer",
        Scope::Worldwide,
        0.95,
    );
    expiring.expires_at = Some(days(10));
    let mut merged_agg = job(
        "himalayas",
        "h2",
        "Acme",
        "Engineer",
        Scope::Worldwide,
        0.95,
    );
    merged_agg.expires_at = Some(days(10));
    ingest(&s, "himalayas", &[expiring, merged_agg]).await;
    ingest(
        &s,
        "jobicy",
        &[job(
            "jobicy",
            "j1",
            "Other",
            "Writer",
            Scope::Worldwide,
            0.8,
        )],
    )
    .await;
    let board = [job(
        "ashby:acme",
        "a1",
        "acme",
        "Engineer",
        Scope::Onsite,
        0.85,
    )];
    ingest_at(&s, "ashby:acme", &board, t0(), true).await;
    assert_eq!(clusters(&s).await.len(), 3);

    let st = ingest_at(&s, "ashby:acme", &board, days(11), true).await;
    assert_eq!(st.closed, 2, "day 11: both Himalayas listings expired");
    assert_eq!(
        clusters(&s).await.len(),
        2,
        "the Engineer job stays active through its live board listing"
    );
    assert_eq!(closed_jobs(&s).await, 1, "the Designer job closes");

    let st = ingest_at(&s, "ashby:acme", &board, days(31), true).await;
    assert_eq!(
        st.closed, 1,
        "day 31: nobody has seen the Jobicy listing for 30 days"
    );
    let left = clusters(&s).await;
    assert_eq!(left.len(), 1);
    assert!(
        left.iter()
            .all(|c| c == &vec!["ashby:acme https://ashby:acme.example/a1".to_string()])
    );
}

#[tokio::test]
async fn posted_at_keeps_the_earliest_date_seen_across_ingests_and_source_drops() {
    let s = store("posted-at").await;
    let mut listing = job(
        "ashby:acme",
        "a1",
        "Acme",
        "Backend Engineer",
        Scope::Worldwide,
        0.9,
    );
    listing.posted_at = Some(days(5));
    ingest_at(&s, "ashby:acme", &[listing.clone()], days(5), true).await;

    let mut bumped = listing.clone();
    bumped.posted_at = Some(days(10));
    let st = ingest_at(&s, "ashby:acme", &[bumped], days(10), true).await;
    assert_eq!(
        (st.updated, st.unchanged),
        (0, 1),
        "a bumped upstream date alone must not rewrite or rebuild the listing"
    );
    assert_eq!(
        s.search("Backend", None, 10, 0).await.unwrap()[0].posted_at,
        Some(days(5))
    );

    let mut cleared = listing.clone();
    cleared.posted_at = None;
    let st = ingest_at(&s, "ashby:acme", &[cleared], days(11), true).await;
    assert_eq!((st.updated, st.unchanged), (0, 1));
    assert_eq!(
        s.search("Backend", None, 10, 0).await.unwrap()[0].posted_at,
        Some(days(5))
    );

    let mut earlier = listing.clone();
    earlier.posted_at = Some(days(2));
    let st = ingest_at(&s, "ashby:acme", &[earlier], days(12), true).await;
    assert_eq!((st.updated, st.unchanged), (1, 0));
    assert_eq!(
        s.search("Backend", None, 10, 0).await.unwrap()[0].posted_at,
        Some(days(2))
    );

    let mut gh_shared = job(
        "greenhouse:beta",
        "g1",
        "Beta",
        "Platform Engineer",
        Scope::Worldwide,
        0.9,
    );
    gh_shared.posted_at = Some(days(1));
    let gh_other_1 = job(
        "greenhouse:beta",
        "g2",
        "Beta",
        "Designer",
        Scope::Worldwide,
        0.9,
    );
    let gh_other_2 = job(
        "greenhouse:beta",
        "g3",
        "Beta",
        "Writer",
        Scope::Worldwide,
        0.9,
    );
    let mut wwr = job(
        "weworkremotely",
        "w1",
        "Beta",
        "Platform Engineer",
        Scope::Worldwide,
        0.8,
    );
    wwr.posted_at = Some(days(7));
    ingest_at(
        &s,
        "greenhouse:beta",
        &[gh_shared, gh_other_1.clone(), gh_other_2.clone()],
        days(7),
        true,
    )
    .await;
    ingest_at(&s, "weworkremotely", &[wwr], days(7), false).await;
    assert_eq!(
        s.search("Platform", None, 10, 0).await.unwrap()[0].posted_at,
        Some(days(1))
    );

    let st = ingest_at(
        &s,
        "greenhouse:beta",
        &[gh_other_1, gh_other_2],
        days(8),
        true,
    )
    .await;
    assert_eq!(st.closed, 1);
    let found = s.search("Platform", None, 10, 0).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].sources.len(), 1);
    assert_eq!(found[0].sources[0].source, "weworkremotely");
    assert_eq!(
        found[0].posted_at,
        Some(days(1)),
        "losing the earlier source must keep the earlier posted_at"
    );
}
