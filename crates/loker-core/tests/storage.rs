mod common;

use common::{days, ingest, job, store};
use loker_core::api;
use loker_core::model::{Scope, TzStrength, TzWindow};
use loker_core::normalize;

#[tokio::test]
async fn every_json_path_the_sql_reads_resolves() {
    let mut j = job(
        "himalayas",
        "h1",
        "Acme",
        "Backend Engineer",
        Scope::Countries,
        0.9,
    );
    j.eligibility.countries = vec!["ID".into()];
    j.eligibility.evidence = Some("unmapped: Atlantis".into());
    j.eligibility.tz = Some(TzWindow {
        from: 5.0,
        to: 9.0,
        strength: TzStrength::Required,
    });
    j.pay = normalize::pay(Some(4000.0), Some(6000.0), Some("USD"), Some("monthly"));
    j.posted_at = Some(days(-3));
    j.description_md = Some("Build things.".into());
    let s = store("json-paths").await;
    ingest(&s, "himalayas", &[j]).await;

    let eval = serde_json::to_value(api::sources_eval(&s).await.unwrap()).unwrap();
    let src = &eval["sources"][0];
    for field in [
        "scope",
        "timezone",
        "pay",
        "payUsd",
        "postedAt",
        "description",
    ] {
        assert_eq!(
            src["coverage"][field], 1.0,
            "sources_eval reads '$.eligibility.scope', '$.eligibility.tz', '$.pay', \
             '$.pay.usdMonth*', '$.postedAt', '$.descriptionMd': coverage.{field}: {src:#}"
        );
    }
    assert_eq!(
        src["locationUnmapped"], 1,
        "sources_eval reads '$.eligibility.evidence': {src:#}"
    );

    let stats = api::stats(&s).await.unwrap();
    assert_eq!(
        stats.by_scope[0].scope, "countries",
        "derived column `scope` (Eligibility::scope)"
    );
    assert_eq!(
        s.search("", Some("ID"), 10, 0).await.unwrap().len(),
        1,
        "generated from '$.eligibility.countries'"
    );
    assert_eq!(s.search("", Some("US"), 10, 0).await.unwrap().len(), 0);

    let mut newer = job(
        "himalayas",
        "h2",
        "Initech",
        "Data Engineer",
        Scope::Worldwide,
        0.9,
    );
    newer.posted_at = Some(days(-1));
    ingest(&s, "himalayas", &[newer]).await;
    let titles: Vec<String> = s
        .search("", None, 10, 0)
        .await
        .unwrap()
        .into_iter()
        .map(|j| j.title)
        .collect();
    assert_eq!(
        titles,
        ["Data Engineer", "Backend Engineer"],
        "`posted_at` ('$.postedAt') orders an empty query newest first"
    );
}

#[tokio::test]
async fn boards_come_due_unchecked_first_then_the_longest_unchecked() {
    use loker_core::board::{Board, BoardCheck};
    let s = store("boards-due").await;
    let board = |id: &str| Board::from_id(id).unwrap();
    let ids = ["ashby:a", "greenhouse:b", "lever:c"];
    s.add_boards("file:x", &ids.map(board)).await.unwrap();
    for id in ["lever:c", "greenhouse:b"] {
        let check = BoardCheck::answered(board(id).slug, true, Some(1), None);
        s.record_board_check(&board(id), Ok(&check)).await.unwrap();
    }
    let due = |cutoff, limit| {
        let s = &s;
        async move {
            let boards = s.boards_due(cutoff, limit).await.unwrap();
            boards.iter().map(ToString::to_string).collect::<Vec<_>>()
        }
    };
    let soon = chrono::Utc::now() - chrono::TimeDelta::days(7);
    assert_eq!(
        due(soon, None).await,
        ["ashby:a"],
        "a fresh check isn't due"
    );
    let later = chrono::Utc::now() + chrono::TimeDelta::days(1);
    assert_eq!(
        due(later, None).await,
        ["ashby:a", "lever:c", "greenhouse:b"],
        "unchecked first, then the oldest check"
    );
    assert_eq!(due(later, Some(2)).await, ["ashby:a", "lever:c"]);

    s.record_board_fetch(&board("lever:c"), None).await.unwrap();
    s.record_board_fetch(&board("greenhouse:b"), Some(0))
        .await
        .unwrap();
    let counts = s.board_counts().await.unwrap();
    let status_of = |want: &str| {
        counts
            .iter()
            .find(|(st, _, _)| st.as_str() == want)
            .map_or(0, |c| c.2)
    };
    assert_eq!(
        (status_of("missing"), status_of("empty"), status_of("live")),
        (1, 1, 0),
        "a fetch that finds no board, or no jobs, says so"
    );
}

#[tokio::test]
async fn live_boards_order_puts_longest_unchecked_first_so_cut_short_runs_do_not_starve() {
    use loker_core::board::{Board, BoardCheck};
    let s = store("live-boards-order").await;
    let board = |id: &str| Board::from_id(id).unwrap();
    let ids = ["ashby:a", "greenhouse:b", "lever:c", "recruitee:d"];
    s.add_boards("file:x", &ids.map(board)).await.unwrap();
    for id in ids {
        let check = BoardCheck::answered(board(id).slug, true, Some(2), None);
        s.record_board_check(&board(id), Ok(&check)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }

    let order = || async {
        s.live_boards()
            .await
            .unwrap()
            .into_iter()
            .map(|(b, _)| b.to_string())
            .collect::<Vec<_>>()
    };

    assert_eq!(order().await, ids);

    let first_half: Vec<String> = order().await.into_iter().take(2).collect();
    for id in &first_half {
        s.record_board_fetch(&board(id), Some(2)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    assert_eq!(
        order().await,
        ["lever:c", "recruitee:d", "ashby:a", "greenhouse:b"],
        "boards fetched in a cut-short run move to the back so the rest go first next time"
    );
}
