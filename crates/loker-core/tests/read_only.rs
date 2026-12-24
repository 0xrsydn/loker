mod common;

use std::path::{Path, PathBuf};

use common::{days, ingest, ingest_at, job, t0};
use loker_core::api::{GetJobsParams, Hit, SearchParams, View, get_jobs, search_jobs, stats};
use loker_core::model::{Job, NewJob, Scope};
use loker_core::store::{JobStatus, Pass, ReadOnlyError, SchemaMismatch, Store};

fn db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loker-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("loker.db")
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

fn jobs() -> Vec<NewJob> {
    let mut backend = job(
        "jobicy",
        "b1",
        "Acme",
        "Senior Backend Engineer",
        Scope::Worldwide,
        0.9,
    );
    backend.description_md = Some("- 5+ years of experience with Go".into());
    vec![
        backend,
        job(
            "jobicy",
            "d1",
            "Globex",
            "Product Designer",
            Scope::Worldwide,
            0.9,
        ),
        job(
            "jobicy",
            "e2",
            "Initech",
            "Frontend Engineer",
            Scope::Worldwide,
            0.9,
        ),
    ]
}

async fn written(name: &str) -> PathBuf {
    let path = db(name);
    let s = Store::open(&path).await.unwrap();
    ingest(&s, "jobicy", &jobs()).await;
    s.close().await;
    path
}

async fn sql(path: &Path, statement: &'static str) {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    sqlx::query(statement).execute(&pool).await.unwrap();
    pool.close().await;
}

fn engineers() -> SearchParams {
    SearchParams {
        q: "engineer".into(),
        view: View::Compact,
        ..Default::default()
    }
}

async fn ids(s: &Store, p: SearchParams) -> Vec<String> {
    search_jobs(s, p)
        .await
        .unwrap()
        .jobs
        .iter()
        .map(|h| match h {
            Hit::Compact(c) => c.id.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn a_read_only_open_serves_the_same_reads_and_never_writes_the_file() {
    let path = written("ro-bytes").await;
    let writer = Store::open(&path).await.unwrap();
    let expected = ids(&writer, engineers()).await;
    let expected_stats = stats(&writer).await.unwrap();
    writer.close().await;
    let before = blake3::hash(&std::fs::read(&path).unwrap());

    let ro = Store::open_read_only(&path, 4).await.unwrap();
    for _ in 0..3 {
        assert_eq!(ids(&ro, engineers()).await, expected);
        let everything = SearchParams {
            view: View::Compact,
            ..Default::default()
        };
        assert_eq!(ids(&ro, everything).await.len(), 3);
    }
    let got = get_jobs(
        &ro,
        GetJobsParams {
            ids: expected.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(got.jobs.len(), 2);
    assert_eq!(stats(&ro).await.unwrap().total, expected_stats.total);
    assert!(ro.data_version().await.unwrap().is_some());
    assert_eq!(ro.job_status(&expected[0]).await.unwrap(), JobStatus::Live);
    ro.close().await;

    assert_eq!(blake3::hash(&std::fs::read(&path).unwrap()), before);
    assert_eq!(
        std::fs::metadata(beside(&path, "-wal")).map_or(0, |m| m.len()),
        0,
        "a read-only connection leaves the WAL empty and never checkpoints"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_searches_run_on_several_connections() {
    let path = written("ro-concurrent").await;
    let ro = Store::open_read_only(&path, 4).await.unwrap();
    let expected = ids(&ro, engineers()).await;
    let handles: Vec<_> = (0..16)
        .map(|_| {
            let ro = ro.clone();
            tokio::spawn(async move {
                let mut all = Vec::new();
                for _ in 0..10 {
                    all.push(ids(&ro, engineers()).await);
                }
                all
            })
        })
        .collect();
    for h in handles {
        for got in h.await.unwrap() {
            assert_eq!(got, expected);
        }
    }
    assert!(
        (2..=4).contains(&ro.connections()),
        "{} connections",
        ro.connections()
    );
}

#[tokio::test]
async fn a_read_only_open_refuses_rows_this_binary_would_rewrite() {
    let path = written("ro-pending").await;
    for (statement, pass) in [
        ("UPDATE canonical_jobs SET content_hash = ''", Pass::Rebuild),
        ("UPDATE canonical_jobs SET merge_stamp = 0", Pass::Merge),
        ("UPDATE canonical_jobs SET role_stamp = 0", Pass::Classify),
        ("UPDATE canonical_jobs SET role_bits = 0", Pass::RoleBits),
        ("UPDATE canonical_jobs SET derived_stamp = 0", Pass::Derive),
    ] {
        sql(&path, statement).await;
        match Store::open_read_only(&path, 2).await.err() {
            Some(ReadOnlyError::Pending(p)) => assert_eq!(p, pass, "{statement}"),
            other => panic!("{statement}: {other:?}"),
        }
        Store::open(&path).await.unwrap().close().await;
        Store::open_read_only(&path, 2).await.unwrap().close().await;
    }
}

#[tokio::test]
async fn a_read_only_open_refuses_another_versions_schema() {
    let cases: [(&'static str, SchemaMismatch); 3] = [
        (
            "DELETE FROM _sqlx_migrations WHERE version = 14",
            SchemaMismatch {
                missing: vec![14],
                ..Default::default()
            },
        ),
        (
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (9999, 'from a newer loker', 1, x'00', 0)",
            SchemaMismatch {
                unknown: vec![9999],
                ..Default::default()
            },
        ),
        (
            "UPDATE _sqlx_migrations SET checksum = x'00' WHERE version = 1",
            SchemaMismatch {
                changed: vec![1],
                ..Default::default()
            },
        ),
    ];
    for (n, (statement, expected)) in cases.into_iter().enumerate() {
        let path = written(&format!("ro-schema-{n}")).await;
        sql(&path, statement).await;
        match Store::open_read_only(&path, 1).await.err() {
            Some(ReadOnlyError::Schema(m)) => assert_eq!(m, expected),
            other => panic!("{statement}: {other:?}"),
        }
    }

    let empty = db("ro-empty");
    std::fs::create_dir_all(empty.parent().unwrap()).unwrap();
    std::fs::write(&empty, "").unwrap();
    match Store::open_read_only(&empty, 1).await.err() {
        Some(ReadOnlyError::Schema(m)) => {
            assert!(m.missing.len() >= 15);
            assert_eq!(m.missing, (1..=m.missing.len() as i64).collect::<Vec<_>>());
        }
        other => panic!("{other:?}"),
    }

    let absent = db("ro-absent");
    assert!(matches!(
        Store::open_read_only(&absent, 1).await.err(),
        Some(ReadOnlyError::Database(_))
    ));
    assert!(!absent.exists(), "a read-only open creates nothing");
}

#[cfg(unix)]
#[tokio::test]
async fn a_read_only_directory_needs_its_wal_and_shm_files_to_exist() {
    use std::os::unix::fs::PermissionsExt;
    let set = |p: &Path, mode: u32| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    let path = written("ro-dir").await;
    let dir = path.parent().unwrap().to_path_buf();
    let (wal, shm) = (beside(&path, "-wal"), beside(&path, "-shm"));
    assert!(!wal.exists() && !shm.exists());

    set(&dir, 0o555);
    let enforced = std::fs::write(dir.join("probe"), "").is_err();
    let without = Store::open_read_only(&path, 1).await.err();
    set(&dir, 0o755);
    if enforced {
        assert!(
            matches!(without, Some(ReadOnlyError::Database(_))),
            "{without:?}"
        );
    }

    Store::open_read_only(&path, 1).await.unwrap().close().await;
    assert!(wal.exists() && shm.exists());
    for f in [&path, &wal, &shm] {
        set(f, 0o444);
    }
    set(&dir, 0o555);
    let found = match Store::open_read_only(&path, 2).await {
        Ok(ro) => {
            let found = ids(&ro, engineers()).await.len();
            ro.close().await;
            Ok(found)
        }
        Err(e) => Err(e),
    };
    set(&dir, 0o755);
    for f in [&path, &wal, &shm] {
        set(f, 0o644);
    }
    assert_eq!(found.unwrap(), 2);
}

#[tokio::test]
async fn the_data_version_is_the_last_completed_ingest() {
    let path = db("ro-version");
    let s = Store::open(&path).await.unwrap();
    assert_eq!(s.data_version().await.unwrap(), None);
    ingest(&s, "jobicy", &jobs()).await;
    let first = s.data_version().await.unwrap().unwrap();
    s.record_failure("jobicy", "timed out").await.unwrap();
    assert_eq!(
        s.data_version().await.unwrap(),
        Some(first),
        "a failed run changes no job"
    );

    let ro = Store::open_read_only(&path, 1).await.unwrap();
    assert_eq!(ro.data_version().await.unwrap(), Some(first));
    ingest_at(&s, "jobicy", &jobs()[..2], days(1), false).await;
    let second = s.data_version().await.unwrap().unwrap();
    assert!(second > first);
    assert_eq!(ro.data_version().await.unwrap(), Some(second));
}

fn id_of(jobs: &[Job], url: &str) -> String {
    jobs.iter()
        .find(|j| j.sources.iter().any(|x| x.url.ends_with(url)))
        .unwrap()
        .id
        .clone()
}

async fn unblocked_merge(name: &str) -> (Store, PathBuf, [String; 3]) {
    let path = db(name);
    let s = Store::open(&path).await.unwrap();
    let legal = |source: &str, id: &str, scope| {
        job(source, id, "Binance", "Legal Project Manager", scope, 0.5)
    };
    let gh = |ids: &[&str]| -> Vec<NewJob> {
        ids.iter()
            .map(|id| legal("greenhouse:binance", id, Scope::Unknown))
            .collect()
    };
    ingest_at(&s, "greenhouse:binance", &gh(&["g1", "g2"]), t0(), true).await;
    ingest_at(
        &s,
        "himalayas",
        &[legal("himalayas", "h1", Scope::Worldwide)],
        days(1),
        false,
    )
    .await;
    let before = s.search("legal", None, 10, 0).await.unwrap();
    assert_eq!(
        before.len(),
        3,
        "two listings from one board block the merge"
    );
    let ids = ["/g1", "/g2", "/h1"].map(|url| id_of(&before, url));
    ingest_at(&s, "greenhouse:binance", &gh(&["g1"]), days(2), true).await;
    (s, path, ids)
}

#[tokio::test]
async fn a_job_id_is_live_closed_merged_or_unknown() {
    let (s, path, [g1, g2, h1]) = unblocked_merge("ro-status").await;
    s.close().await;

    let ro = Store::open_read_only(&path, 1).await.unwrap();
    assert_eq!(ro.job_status(&g1).await.unwrap(), JobStatus::Live);
    assert_eq!(
        ro.job_status(&g2).await.unwrap(),
        JobStatus::Closed {
            closed_at: Some(days(2))
        }
    );
    assert_eq!(
        ro.job_status(&h1).await.unwrap(),
        JobStatus::Merged { into: g1 },
        "closing g2 unblocks the merge, which keeps the older job"
    );
    assert_eq!(
        ro.job_status("j_0000000000").await.unwrap(),
        JobStatus::Unknown
    );
}

#[tokio::test]
async fn a_merged_id_follows_its_job_when_that_closes() {
    let (s, _, [g1, _, h1]) = unblocked_merge("ro-merged-closed").await;
    ingest_at(&s, "jobicy", &[], days(40), false).await;
    assert_eq!(
        s.job_status(&g1).await.unwrap(),
        JobStatus::Closed {
            closed_at: Some(days(40))
        }
    );
    assert_eq!(
        s.job_status(&h1).await.unwrap(),
        JobStatus::Merged { into: g1 }
    );
}

#[tokio::test]
async fn a_chain_of_merges_resolves_to_the_last_survivor() {
    let path = db("ro-chain");
    let s = Store::open(&path).await.unwrap();
    let acme =
        |source: &str, id: &str, title: &str| job(source, id, "Acme", title, Scope::Worldwide, 0.8);
    ingest_at(
        &s,
        "greenhouse:acme",
        &[acme("greenhouse:acme", "g1", "Dev")],
        t0(),
        false,
    )
    .await;
    ingest_at(
        &s,
        "himalayas",
        &[acme("himalayas", "h1", "Developer")],
        days(1),
        false,
    )
    .await;
    ingest_at(
        &s,
        "jobicy",
        &[acme("jobicy", "j1", "Engineer")],
        days(2),
        false,
    )
    .await;
    let all = s.search("", None, 10, 0).await.unwrap();
    let [c, b, a] = ["/g1", "/h1", "/j1"].map(|url| id_of(&all, url));
    assert_eq!(all.len(), 3);

    ingest_at(
        &s,
        "jobicy",
        &[acme("jobicy", "j1", "Developer")],
        days(3),
        false,
    )
    .await;
    assert_eq!(
        s.job_status(&a).await.unwrap(),
        JobStatus::Merged { into: b.clone() }
    );

    ingest_at(
        &s,
        "greenhouse:acme",
        &[acme("greenhouse:acme", "g1", "Developer")],
        days(4),
        false,
    )
    .await;
    assert_eq!(s.search("", None, 10, 0).await.unwrap().len(), 1);
    for merged in [&a, &b] {
        assert_eq!(
            s.job_status(merged).await.unwrap(),
            JobStatus::Merged { into: c.clone() },
            "{merged}"
        );
    }
    assert_eq!(s.job_status(&c).await.unwrap(), JobStatus::Live);
}

#[tokio::test]
async fn a_read_only_open_reads_a_jobs_stored_description() {
    let path = written("ro-description").await;
    let ro = Store::open_read_only(&path, 1).await.unwrap();
    let all = ro.search("", None, 10, 0).await.unwrap();
    let (backend, designer) = (id_of(&all, "/b1"), id_of(&all, "/d1"));
    assert_eq!(
        ro.job_description(&backend).await.unwrap().as_deref(),
        Some("- 5+ years of experience with Go")
    );
    assert_eq!(ro.job_description(&designer).await.unwrap(), None);
    assert_eq!(ro.job_description("j_0000000000").await.unwrap(), None);
}

#[tokio::test]
async fn the_live_source_count_is_the_sources_with_a_live_listing() {
    let path = db("ro-sources");
    let s = Store::open(&path).await.unwrap();
    assert_eq!(s.live_source_count().await.unwrap(), 0);
    let at = |source: &str, id: &str| job(source, id, "Acme", id, Scope::Worldwide, 0.8);
    ingest(&s, "jobicy", &[at("jobicy", "j1"), at("jobicy", "j2")]).await;
    ingest(&s, "greenhouse:acme", &[at("greenhouse:acme", "g1")]).await;
    ingest(&s, "ashby:acme", &[at("ashby:acme", "a1")]).await;
    assert_eq!(s.live_source_count().await.unwrap(), 3);
    ingest_at(&s, "himalayas", &[at("himalayas", "h1")], days(40), false).await;
    s.close().await;

    let ro = Store::open_read_only(&path, 1).await.unwrap();
    assert_eq!(
        ro.live_source_count().await.unwrap(),
        1,
        "the other sources' listings went stale"
    );
}
