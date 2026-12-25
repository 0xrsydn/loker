use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use sqlx::Row;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
};

use crate::board::{Ats, Board, BoardCheck, BoardStatus};
use crate::classify;
use crate::dedup::{self, Linked, Member, Plan};
use crate::derived;
use crate::model::{IngestStats, Job, JobSource, NewJob, SourceKind};
use crate::normalize::{company_key, title_key};
use crate::role::JobRole;
use crate::role_model::{self, LocalRoleModel};

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
    read_pool: SqlitePool,
}

const OUTDATED_LISTINGS: &str =
    "SELECT source_id, source_job_id, canonical_job_id, company_key, title_key, 'expired'
     FROM source_jobs INDEXED BY source_jobs_expiry
     WHERE status = 'live' AND expires_at IS NOT NULL AND julianday(expires_at) < julianday(?1)
     UNION ALL
     SELECT source_id, source_job_id, canonical_job_id, company_key, title_key, 'stale'
     FROM source_jobs INDEXED BY source_jobs_stale
     WHERE status = 'live' AND julianday(fetched_at) < julianday(?2)
       AND NOT (expires_at IS NOT NULL AND julianday(expires_at) < julianday(?1))";

const SOURCES_OF_LISTING: &str = "SELECT count(DISTINCT o.source_id) FROM source_jobs s
     JOIN source_jobs o ON o.canonical_job_id = s.canonical_job_id AND +o.status = 'live'
     WHERE s.source_id = ? AND s.source_job_id = ?";

const SOURCE_OVERLAPS: &str =
    "SELECT a.source_id AS a, b.source_id AS b, count(DISTINCT a.canonical_job_id) AS n
     FROM source_jobs a JOIN source_jobs b
       ON a.canonical_job_id = b.canonical_job_id AND a.source_id < b.source_id
     WHERE a.status = 'live' AND +b.status = 'live'
     GROUP BY 1, 2 ORDER BY n DESC";

const LISTINGS_OF_KEY: &str =
    "SELECT s.source_id, s.source_job_id, s.canonical_job_id FROM source_jobs s
     JOIN canonical_jobs c ON c.id = s.canonical_job_id
     WHERE s.company_key = ? AND s.title_key = ? AND s.job IS NOT NULL AND +s.status = 'live'
     ORDER BY c.first_seen, c.id, s.source_id, s.source_job_id";

const LISTINGS_OF_SOURCE: &str =
    "SELECT source_job_id, canonical_job_id, company_key, title_key FROM source_jobs
     WHERE source_id = ? AND status = 'live'";

const DERIVE_PENDING: &str =
    "SELECT id, job FROM canonical_jobs WHERE derived_stamp < ?1 OR derived_stamp > ?1 LIMIT ?2";

const MERGE_PENDING: &str =
    "SELECT id, last_seen, content_hash, closed_at, fts_rowid FROM canonical_jobs
     WHERE merge_stamp < ?1 OR merge_stamp > ?1 LIMIT ?2";

const LISTINGS_OF_CANONICALS: &str =
    "SELECT canonical_job_id, source_kind, source_id, source_job_id, job, status
     FROM source_jobs WHERE canonical_job_id IN (SELECT value FROM json_each(?1))";

const CLASSIFY_PENDING: &str =
    "SELECT id, job FROM canonical_jobs WHERE role_stamp < ?1 OR role_stamp > ?1 LIMIT ?2";

const ROLE_BITS_PENDING: &str =
    "SELECT id, role FROM canonical_jobs WHERE role IS NOT NULL AND role_bits = 0 LIMIT ?1";

const ROLE_ANSWERS_BY_KEYS: &str =
    "SELECT key, answer FROM role_answers WHERE key IN (SELECT value FROM json_each(?1))";

const ROLE_ANSWER_MODELS_BY_KEYS: &str =
    "SELECT key, model, answer FROM role_answers WHERE key IN (SELECT value FROM json_each(?1))";

const LIVE_RAW_BY_IDS: &str = "SELECT source_job_id, raw_data FROM source_jobs
     WHERE source_id = ?1 AND source_job_id IN (SELECT value FROM json_each(?2)) AND +status = 'live'";

const LIVE_RAW_PAGE: &str = "SELECT source_job_id, raw_data FROM source_jobs
     WHERE source_id = ?1 AND source_job_id > ?2 AND +status = 'live'
     ORDER BY source_job_id LIMIT ?3";

const ACTIVE_JOBS_BY_IDS: &str =
    "SELECT id, job FROM canonical_jobs WHERE id IN (SELECT value FROM json_each(?1))";

const LAST_RUNS: &str = "SELECT r.* FROM ingestion_runs r
     JOIN (SELECT max(id) AS id FROM ingestion_runs GROUP BY source_id) m ON m.id = r.id
     ORDER BY r.source_id";

const LISTING_OF_ID: &str = "SELECT canonical_job_id, content_hash, company_key, title_key, status,
            json_extract(job, '$.postedAt') AS posted_at
     FROM source_jobs WHERE source_id = ? AND source_job_id = ?";

const REBUILD_PENDING: &str =
    "SELECT id, last_seen FROM canonical_jobs WHERE content_hash = '' LIMIT ?1";
const SCOPE_COUNTS: &str = "SELECT scope, count(*) AS n FROM canonical_jobs WHERE status = 'active' GROUP BY scope ORDER BY n DESC";
const LAST_COMPLETED_RUN: &str =
    "SELECT completed_at FROM ingestion_runs WHERE status = 'completed' ORDER BY id DESC LIMIT 1";
const JOB_STATUS: &str = "SELECT status, closed_at FROM canonical_jobs WHERE id = ?";
const MERGED_INTO: &str = "SELECT m.into_id FROM merged_jobs m
     JOIN canonical_jobs c ON c.id = m.into_id WHERE m.id = ?";
const RECORD_MERGE: &str = "INSERT OR REPLACE INTO merged_jobs (id, into_id, merged_at)
     SELECT ?1, COALESCE((SELECT into_id FROM merged_jobs WHERE id = ?2
                          AND NOT EXISTS (SELECT 1 FROM canonical_jobs WHERE id = ?2)), ?2), ?3
     WHERE NOT EXISTS (SELECT 1 FROM canonical_jobs WHERE id = ?1)";
const REPOINT_MERGES: &str = "UPDATE merged_jobs SET into_id = ?2
     WHERE into_id = ?1 AND NOT EXISTS (SELECT 1 FROM canonical_jobs WHERE id = ?1)";

const JOB_JSON: &str = "SELECT job FROM canonical_jobs WHERE id = ?";
const LIVE_SOURCES: &str = "WITH RECURSIVE s(id) AS (
       SELECT min(source_id) FROM source_jobs WHERE status = 'live'
       UNION ALL
       SELECT (SELECT min(source_id) FROM source_jobs WHERE status = 'live' AND source_id > s.id)
       FROM s WHERE s.id IS NOT NULL)
     SELECT count(id) FROM s";

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

macro_rules! sources_col {
    () => {
        "(SELECT json_group_array(json_object('source', s.source_id, 'url', s.source_url))
          FROM source_jobs s WHERE s.canonical_job_id = c.id
            AND (s.status = 'live' OR c.status = 'closed')) AS sources"
    };
}

macro_rules! search_filters {
    () => {
        " AND c.status = 'active'
          AND (?3 IS NULL OR ((?8 AND IFNULL(c.scope, '') IN ('onsite', 'hybrid'))
               OR (IFNULL(c.scope, '') NOT IN ('onsite', 'hybrid')
                   AND (c.scope <> 'countries'
                        OR COALESCE(json_extract(c.eligibility, '$.elsewhere'), 'excluded') <> 'excluded'
                        OR EXISTS (SELECT 1 FROM json_each(c.eligibility, '$.countries') WHERE value = ?3)))))
          AND (?4 IS NULL OR julianday(c.posted) >= julianday(?4))
          AND (?5 IS NULL OR c.seniority IN (SELECT value FROM json_each(?5)))
          AND (?6 IS NULL OR c.min_years IS NULL OR c.min_years <= ?6)
          AND (?7 IS NULL OR (c.role_bits & ?7) <> 0)"
    };
}

macro_rules! fts_from {
    () => {
        " FROM jobs_fts JOIN canonical_jobs c ON c.fts_rowid = jobs_fts.rowid WHERE jobs_fts MATCH ?1"
    };
}

macro_rules! fts_from_all_words {
    () => {
        " FROM jobs_fts JOIN canonical_jobs c ON c.fts_rowid = jobs_fts.rowid WHERE jobs_fts MATCH ?2"
    };
}

macro_rules! fts_all_words {
    () => {
        "(jobs_fts.rowid IN (SELECT rowid FROM jobs_fts WHERE jobs_fts MATCH ?2))"
    };
}

macro_rules! fts_order {
    () => {
        " ORDER BY CASE WHEN ?9 THEN 0 ELSE all_words END DESC,
                   CASE WHEN ?10 THEN c.posted END DESC,
                   bm25(jobs_fts, 1.0, 5.0, 1.0, 1.0), c.id"
    };
}

macro_rules! fts_order_all_words {
    () => {
        " ORDER BY CASE WHEN ?10 THEN c.posted END DESC,
                   bm25(jobs_fts, 1.0, 5.0, 1.0, 1.0), c.id"
    };
}

macro_rules! list_from {
    () => {
        " FROM canonical_jobs c WHERE 1"
    };
}

macro_rules! list_order {
    () => {
        " ORDER BY c.posted DESC, c.id"
    };
}

macro_rules! job_cols {
    () => {
        "c.id, c.job, c.first_seen, c.status, c.role, c.seniority, c.visa, c.experience, "
    };
}

pub const STALE_AFTER_DAYS: i64 = 30;

#[derive(Debug, Clone, Default)]
pub struct SearchFilter {
    pub q: String,
    pub any_word: bool,
    pub newest: bool,
    pub country: Option<String>,
    pub accept_onsite: bool,
    pub posted_after: Option<String>,
    pub seniority: Option<String>,
    pub max_years: Option<i64>,
    pub role_mask: Option<i64>,
}

pub struct Candidate {
    pub id: String,
    pub partial: bool,
    pub eligibility: String,
}

type SqliteQuery<'q> = sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>;

impl SearchFilter {
    fn fts(&self) -> Option<(String, String)> {
        fts_query(&self.q, true).zip(fts_query(&self.q, false))
    }

    fn bind<'q>(
        &'q self,
        query: SqliteQuery<'q>,
        fts: &'q Option<(String, String)>,
    ) -> SqliteQuery<'q> {
        query
            .bind(fts.as_ref().map(|f| f.0.as_str()))
            .bind(fts.as_ref().map(|f| f.1.as_str()))
            .bind(self.country.as_deref())
            .bind(self.posted_after.as_deref())
            .bind(self.seniority.as_deref())
            .bind(self.max_years)
            .bind(self.role_mask)
            .bind(self.accept_onsite)
    }
}

pub struct Batch {
    pub source: SourceMeta,
    pub jobs: Vec<NewJob>,
    pub raw_json: Vec<String>,
    pub skipped: u32,
    pub complete_ids: Option<BTreeSet<String>>,
    pub now: DateTime<Utc>,
    pub company_logos: bool,
}

#[derive(Debug, Clone)]
pub struct SourceMeta {
    pub id: String,
    pub kind: SourceKind,
    pub dated_by_age: bool,
}

impl Store {
    pub async fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let opts = SqliteConnectOptions::from_str("sqlite://")?
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true)
            .pragma("cache_size", "-65536");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        let read_opts = SqliteConnectOptions::from_str("sqlite://")?
            .filename(path)
            .read_only(true)
            .busy_timeout(Duration::from_secs(5))
            .pragma("cache_size", "-8192");
        let read_pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(read_opts)
            .await?;
        let store = Self { pool, read_pool };
        store.rebuild_pending().await?;
        store.merge_pending().await?;
        store.classify_pending().await?;
        store.role_bits_pending().await?;
        store.derive_pending().await?;
        Ok(store)
    }

    pub async fn open_read_only(path: &Path, readers: u32) -> Result<Self, ReadOnlyError> {
        let opts = SqliteConnectOptions::from_str("sqlite://")?
            .filename(path)
            .read_only(true)
            .busy_timeout(Duration::from_secs(5))
            .pragma("cache_size", "-65536");
        let pool = SqlitePoolOptions::new()
            .max_connections(readers.max(1))
            .connect_with(opts)
            .await?;
        let read_pool = pool.clone();
        let store = Self { pool, read_pool };
        if let Err(e) = store.check_versions().await {
            store.close().await;
            return Err(e);
        }
        Ok(store)
    }

    async fn check_versions(&self) -> Result<(), ReadOnlyError> {
        let tracked: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations')",
        )
        .fetch_one(&self.pool)
        .await?;
        let applied: HashMap<i64, Vec<u8>> = if tracked {
            sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations WHERE success")
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .collect()
        } else {
            HashMap::new()
        };
        let embedded: HashMap<i64, &[u8]> = MIGRATOR
            .iter()
            .filter(|m| m.migration_type.is_up_migration())
            .map(|m| (m.version, &*m.checksum))
            .collect();
        let mut mismatch = SchemaMismatch::default();
        for (version, checksum) in &embedded {
            match applied.get(version) {
                None => mismatch.missing.push(*version),
                Some(c) if c.as_slice() != *checksum => mismatch.changed.push(*version),
                Some(_) => {}
            }
        }
        mismatch.unknown = applied
            .keys()
            .filter(|v| !embedded.contains_key(v))
            .copied()
            .collect();
        if mismatch != SchemaMismatch::default() {
            mismatch.missing.sort_unstable();
            mismatch.unknown.sort_unstable();
            mismatch.changed.sort_unstable();
            return Err(ReadOnlyError::Schema(mismatch));
        }
        if let Some(pass) = self.pending_pass().await? {
            return Err(ReadOnlyError::Pending(pass));
        }
        Ok(())
    }

    async fn pending_pass(&self) -> Result<Option<Pass>, sqlx::Error> {
        let rebuild = sqlx::query(REBUILD_PENDING)
            .bind(1)
            .fetch_optional(&self.pool);
        if rebuild.await?.is_some() {
            return Ok(Some(Pass::Rebuild));
        }
        let merge = sqlx::query(MERGE_PENDING).bind(*dedup::STAMP).bind(1);
        if merge.fetch_optional(&self.pool).await?.is_some() {
            return Ok(Some(Pass::Merge));
        }
        let classify = sqlx::query(CLASSIFY_PENDING).bind(classify::STAMP).bind(1);
        if classify.fetch_optional(&self.pool).await?.is_some() {
            return Ok(Some(Pass::Classify));
        }
        let role_bits = sqlx::query(ROLE_BITS_PENDING)
            .bind(1)
            .fetch_optional(&self.pool);
        if role_bits.await?.is_some() {
            return Ok(Some(Pass::RoleBits));
        }
        let derive = sqlx::query(DERIVE_PENDING).bind(*derived::STAMP).bind(1);
        if derive.fetch_optional(&self.pool).await?.is_some() {
            return Ok(Some(Pass::Derive));
        }
        Ok(None)
    }

    pub async fn close(&self) {
        self.read_pool.close().await;
        self.pool.close().await;
    }

    pub fn connections(&self) -> u32 {
        self.pool.size()
    }

    pub async fn data_version(&self) -> anyhow::Result<Option<DateTime<Utc>>> {
        let at: Option<String> = sqlx::query_scalar(LAST_COMPLETED_RUN)
            .fetch_optional(&self.pool)
            .await?;
        Ok(at
            .map(|t| DateTime::parse_from_rfc3339(&t).map(|t| t.with_timezone(&Utc)))
            .transpose()?)
    }

    pub async fn job_status(&self, id: &str) -> anyhow::Result<JobStatus> {
        let row: Option<(String, Option<String>)> = sqlx::query_as(JOB_STATUS)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(match row {
            None => {
                let into: Option<String> = sqlx::query_scalar(MERGED_INTO)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await?;
                into.map_or(JobStatus::Unknown, |into| JobStatus::Merged { into })
            }
            Some((status, _)) if status == "active" => JobStatus::Live,
            Some((_, closed_at)) => JobStatus::Closed {
                closed_at: closed_at
                    .map(|t| DateTime::parse_from_rfc3339(&t).map(|t| t.with_timezone(&Utc)))
                    .transpose()?,
            },
        })
    }

    pub async fn job_description(&self, id: &str) -> anyhow::Result<Option<String>> {
        let job: Option<String> = sqlx::query_scalar(JOB_JSON)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(job
            .map(|j| serde_json::from_str::<NewJob>(&j))
            .transpose()?
            .and_then(|j| j.description_md))
    }

    pub async fn live_source_count(&self) -> anyhow::Result<u32> {
        let n: i64 = sqlx::query_scalar(LIVE_SOURCES)
            .fetch_one(&self.pool)
            .await?;
        Ok(n as u32)
    }

    async fn derive_pending(&self) -> anyhow::Result<()> {
        const CHUNK: i64 = 4000;
        let stamp = *derived::STAMP;
        loop {
            let pending: Vec<(String, String)> = sqlx::query_as(DERIVE_PENDING)
                .bind(stamp)
                .bind(CHUNK)
                .fetch_all(&self.pool)
                .await?;
            if pending.is_empty() {
                return Ok(());
            }
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let per = pending.len().div_ceil(threads);
            let cols: Vec<DerivedCols> = std::thread::scope(|scope| {
                let handles: Vec<_> = pending
                    .chunks(per)
                    .map(|chunk| {
                        scope.spawn(move || {
                            chunk
                                .iter()
                                .map(|(_, job)| DerivedCols::of(&serde_json::from_str(job)?))
                                .collect::<anyhow::Result<Vec<_>>>()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("deriving panicked"))
                    .collect::<anyhow::Result<Vec<Vec<_>>>>()
            })?
            .into_iter()
            .flatten()
            .collect();
            let mut tx = self.pool.begin().await?;
            for ((id, _), c) in pending.iter().zip(&cols) {
                c.write(&mut tx, id).await?;
            }
            tx.commit().await?;
        }
    }

    async fn merge_pending(&self) -> anyhow::Result<()> {
        const CHUNK: i64 = 2000;
        let stamp = *dedup::STAMP;
        let mut cached_roles: Option<HashMap<String, classify::RoleAnswer>> = None;
        loop {
            let pending: Vec<PendingMerge> = sqlx::query_as::<
                _,
                (String, String, String, Option<String>, Option<i64>),
            >(MERGE_PENDING)
            .bind(stamp)
            .bind(CHUNK)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(
                |(id, last_seen, content_hash, closed_at, fts_rowid)| PendingMerge {
                    id,
                    last_seen,
                    content_hash,
                    closed_at,
                    fts_rowid,
                },
            )
            .collect();
            if pending.is_empty() {
                return Ok(());
            }
            if cached_roles.is_none() {
                cached_roles = Some(
                    sqlx::query_as::<_, (String, String)>("SELECT key, answer FROM role_answers")
                        .fetch_all(&self.pool)
                        .await?
                        .into_iter()
                        .map(|(k, a)| Ok((k, serde_json::from_str(&a)?)))
                        .collect::<anyhow::Result<_>>()?,
                );
            }
            let roles = cached_roles.as_ref().expect("role cache loaded");
            let ids: Vec<&str> = pending.iter().map(|p| p.id.as_str()).collect();
            let raw_rows: Vec<(String, String, String, String, Option<String>, String)> =
                sqlx::query_as(LISTINGS_OF_CANONICALS)
                    .bind(serde_json::to_string(&ids)?)
                    .fetch_all(&self.pool)
                    .await?;
            let mut by_canonical: HashMap<String, Vec<RawListing>> =
                HashMap::with_capacity(pending.len());
            for (cid, kind, source_id, source_job_id, job, status) in raw_rows {
                by_canonical.entry(cid).or_default().push(RawListing {
                    kind,
                    source_id,
                    source_job_id,
                    job,
                    status,
                });
            }
            let work: Vec<(PendingMerge, Vec<RawListing>)> = pending
                .into_iter()
                .map(|p| {
                    let listings = by_canonical.remove(&p.id).unwrap_or_default();
                    (p, listings)
                })
                .collect();
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let per = work.len().div_ceil(threads);
            let actions: Vec<MergeAction> = std::thread::scope(|scope| {
                let handles: Vec<_> = work
                    .chunks(per)
                    .map(|chunk| {
                        scope.spawn(move || {
                            chunk
                                .iter()
                                .map(|(p, listings)| plan_merge(p, listings, roles))
                                .collect::<anyhow::Result<Vec<_>>>()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("merging panicked"))
                    .collect::<anyhow::Result<Vec<Vec<_>>>>()
            })?
            .into_iter()
            .flatten()
            .collect();
            let mut tx = self.pool.begin().await?;
            let mut unchanged: Vec<String> = Vec::new();
            for action in actions {
                match action {
                    MergeAction::StampOnly(id) => unchanged.push(id),
                    MergeAction::Delete { id, fts_rowid } => {
                        if let Some(r) = fts_rowid {
                            sqlx::query("DELETE FROM jobs_fts WHERE rowid = ?")
                                .bind(r)
                                .execute(&mut *tx)
                                .await?;
                        }
                        sqlx::query("DELETE FROM canonical_jobs WHERE id = ?")
                            .bind(&id)
                            .execute(&mut *tx)
                            .await?;
                    }
                    MergeAction::Rewrite(r) => {
                        sqlx::query(
                            "UPDATE canonical_jobs SET job = ?, content_hash = ?, last_seen = ?, status = ?,
                               closed_at = ?, role = ?, role_bits = ?, role_stamp = ?, eligibility = ?, scope = ?, posted = ?,
                               seniority = ?, visa = ?, experience = ?, min_years = ?, derived_stamp = ?,
                               merge_stamp = ?
                             WHERE id = ?",
                        )
                        .bind(&r.job)
                        .bind(&r.hash)
                        .bind(&r.last_seen)
                        .bind(r.status)
                        .bind(&r.closed_at)
                        .bind(&r.role)
                        .bind(r.role_bits)
                        .bind(classify::STAMP)
                        .bind(&r.derived.eligibility)
                        .bind(&r.derived.scope)
                        .bind(&r.derived.posted)
                        .bind(&r.derived.seniority)
                        .bind(&r.derived.visa)
                        .bind(&r.derived.experience)
                        .bind(r.derived.min_years)
                        .bind(*derived::STAMP)
                        .bind(stamp)
                        .bind(&r.id)
                        .execute(&mut *tx)
                        .await?;
                        if let Some(kept) = r.fts_rowid {
                            sqlx::query("DELETE FROM jobs_fts WHERE rowid = ?")
                                .bind(kept)
                                .execute(&mut *tx)
                                .await?;
                        }
                        let rowid = sqlx::query(
                            "INSERT INTO jobs_fts (rowid, job_id, title, company, description) VALUES (?, ?, ?, ?, ?)",
                        )
                        .bind(r.fts_rowid)
                        .bind(&r.id)
                        .bind(&r.title)
                        .bind(&r.company)
                        .bind(&r.description_md)
                        .execute(&mut *tx)
                        .await?
                        .last_insert_rowid();
                        if r.fts_rowid != Some(rowid) {
                            sqlx::query("UPDATE canonical_jobs SET fts_rowid = ? WHERE id = ?")
                                .bind(rowid)
                                .bind(&r.id)
                                .execute(&mut *tx)
                                .await?;
                        }
                    }
                }
            }
            if !unchanged.is_empty() {
                sqlx::query(
                    "UPDATE canonical_jobs SET merge_stamp = ?1 WHERE id IN (SELECT value FROM json_each(?2))",
                )
                .bind(stamp)
                .bind(serde_json::to_string(&unchanged)?)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
        }
    }

    async fn classify_pending(&self) -> anyhow::Result<()> {
        const CHUNK: i64 = 2000;
        loop {
            let pending: Vec<(String, String)> = sqlx::query_as(CLASSIFY_PENDING)
                .bind(classify::STAMP)
                .bind(CHUNK)
                .fetch_all(&self.pool)
                .await?;
            if pending.is_empty() {
                return Ok(());
            }
            let parsed: Vec<(String, NewJob, String)> = pending
                .into_iter()
                .map(|(id, job)| {
                    let parsed: NewJob = serde_json::from_str(&job)?;
                    let key = classify::answer_key(&parsed);
                    Ok((id, parsed, key))
                })
                .collect::<anyhow::Result<_>>()?;
            let mut keys: Vec<&str> = parsed.iter().map(|(_, _, k)| k.as_str()).collect();
            keys.sort_unstable();
            keys.dedup();
            let answers: HashMap<String, classify::RoleAnswer> =
                sqlx::query_as::<_, (String, String)>(ROLE_ANSWERS_BY_KEYS)
                    .bind(serde_json::to_string(&keys)?)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(|(k, a)| Ok((k, serde_json::from_str(&a)?)))
                    .collect::<anyhow::Result<_>>()?;
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let per = parsed.len().div_ceil(threads);
            let roles: Vec<(Option<String>, i64)> = std::thread::scope(|scope| {
                let answers = &answers;
                let handles: Vec<_> = parsed
                    .chunks(per)
                    .map(|chunk| {
                        scope.spawn(move || {
                            chunk
                                .iter()
                                .map(|(_, job, key)| {
                                    role_cols(classify::classify_with(job, answers.get(key)))
                                })
                                .collect::<anyhow::Result<Vec<_>>>()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("classifying panicked"))
                    .collect::<anyhow::Result<Vec<Vec<_>>>>()
            })?
            .into_iter()
            .flatten()
            .collect();
            let mut tx = self.pool.begin().await?;
            for ((id, _, _), (role, role_bits)) in parsed.iter().zip(roles) {
                sqlx::query(
                    "UPDATE canonical_jobs SET role = ?, role_bits = ?, role_stamp = ? WHERE id = ?",
                )
                .bind(role)
                .bind(role_bits)
                .bind(classify::STAMP)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
        }
    }

    async fn role_bits_pending(&self) -> anyhow::Result<()> {
        const CHUNK: i64 = 4000;
        loop {
            let pending: Vec<(String, String)> = sqlx::query_as(ROLE_BITS_PENDING)
                .bind(CHUNK)
                .fetch_all(&self.pool)
                .await?;
            if pending.is_empty() {
                return Ok(());
            }
            let mut tx = self.pool.begin().await?;
            for (id, role) in pending {
                let role: JobRole = serde_json::from_str(&role)?;
                sqlx::query("UPDATE canonical_jobs SET role_bits = ? WHERE id = ?")
                    .bind(role.bits())
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        }
    }

    /// Rebuild every canonical job a migration left with an empty hash (0005
    /// assembles its JSON from the old columns), keeping its `last_seen`.
    async fn rebuild_pending(&self) -> anyhow::Result<()> {
        const CHUNK: i64 = 2000;
        loop {
            let pending: Vec<(String, String)> = sqlx::query_as(REBUILD_PENDING)
                .bind(CHUNK)
                .fetch_all(&self.pool)
                .await?;
            if pending.is_empty() {
                return Ok(());
            }
            let ids: Vec<&str> = pending.iter().map(|(id, _)| id.as_str()).collect();
            let mut tx = self.pool.begin().await?;
            for (id, last_seen) in &pending {
                rebuild_canonical(&mut tx, id, last_seen).await?;
            }
            // A job with no usable listing JSON (pre-0002 rows) keeps the assembled
            // JSON; hash it so it isn't revisited on every open.
            let left: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT id, status, job FROM canonical_jobs
                 WHERE id IN (SELECT value FROM json_each(?1)) AND content_hash = ''",
            )
            .bind(serde_json::to_string(&ids)?)
            .fetch_all(&mut *tx)
            .await?;
            for (id, status, job) in left {
                sqlx::query("UPDATE canonical_jobs SET content_hash = ? WHERE id = ?")
                    .bind(content_hash(&[&status, &job]))
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        }
    }

    pub async fn ingest(&self, batch: Batch) -> anyhow::Result<IngestStats> {
        let Batch {
            source,
            jobs,
            raw_json,
            skipped,
            complete_ids,
            now,
            company_logos,
        } = batch;
        let ts = now.to_rfc3339();
        let mut stats = IngestStats {
            fetched: jobs.len() as u32 + skipped,
            skipped,
            ..Default::default()
        };
        let mut tx = self.pool.begin().await?;

        let mut touched_keys: BTreeSet<(String, String)> = BTreeSet::new();
        let mut rebuild: BTreeSet<String> = BTreeSet::new();
        let mut changed: Vec<(String, (String, String))> = Vec::new();
        let mut raw_iter = raw_json.into_iter();

        for mut job in jobs {
            let pre_raw = raw_iter.next();
            job.source_id = source.id.clone();
            if !company_logos {
                job.company_logo = None;
            }
            let key = (company_key(&job.company), title_key(&job.title));
            let existing = sqlx::query(LISTING_OF_ID)
                .bind(&source.id)
                .bind(&job.source_job_id)
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(stored) = existing
                .as_ref()
                .and_then(|row| row.get::<Option<String>, _>("posted_at"))
                .and_then(|t| DateTime::parse_from_rfc3339(&t).ok())
                .map(|t| t.with_timezone(&Utc))
            {
                job.posted_at = Some(match job.posted_at {
                    Some(incoming) if !source.dated_by_age => stored.min(incoming),
                    _ => stored,
                });
            }
            let json = serde_json::to_string(&job)?;
            let hash = content_hash(&[&json]);
            let expires = job.expires_at.map(|t| t.to_rfc3339());

            match existing {
                Some(row) if row.get::<String, _>("content_hash") == hash => {
                    let cid: String = row.get("canonical_job_id");
                    let was_gone = row.get::<String, _>("status") == "gone";
                    sqlx::query(
                        "UPDATE source_jobs SET fetched_at = ?, status = 'live', gone_at = NULL, gone_reason = NULL
                         WHERE source_id = ? AND source_job_id = ?",
                    )
                    .bind(&ts).bind(&source.id).bind(&job.source_job_id)
                    .execute(&mut *tx)
                    .await?;
                    // Status is only ever set by `rebuild_canonical`.
                    sqlx::query("UPDATE canonical_jobs SET last_seen = ? WHERE id = ?")
                        .bind(&ts)
                        .bind(&cid)
                        .execute(&mut *tx)
                        .await?;
                    if was_gone {
                        stats.reopened += 1;
                        rebuild.insert(cid);
                        touched_keys.insert(key);
                    } else {
                        stats.unchanged += 1;
                    }
                }
                Some(row) => {
                    let mut cid: String = row.get("canonical_job_id");
                    if row.get::<String, _>("status") == "gone" {
                        stats.reopened += 1;
                    }
                    let old_key = (
                        row.get::<String, _>("company_key"),
                        row.get::<String, _>("title_key"),
                    );
                    if old_key != key {
                        let shared: i64 = sqlx::query_scalar(
                            "SELECT count(*) FROM source_jobs WHERE canonical_job_id = ?",
                        )
                        .bind(&cid)
                        .fetch_one(&mut *tx)
                        .await?;
                        if shared > 1 {
                            rebuild.insert(cid.clone());
                            cid = new_canonical(&mut tx, &job, &ts).await?;
                        }
                        touched_keys.insert(old_key);
                    }
                    let raw_data = pre_raw.unwrap_or_else(|| job.raw.to_string());
                    sqlx::query(
                        "UPDATE source_jobs SET canonical_job_id = ?, source_url = ?, source_kind = ?, job = ?,
                           raw_data = ?, content_hash = ?, company_key = ?, title_key = ?, fetched_at = ?,
                           expires_at = ?, status = 'live', gone_at = NULL, gone_reason = NULL
                         WHERE source_id = ? AND source_job_id = ?",
                    )
                    .bind(&cid).bind(&job.source_url).bind(source.kind.as_str()).bind(&json)
                    .bind(&raw_data).bind(&hash).bind(&key.0).bind(&key.1).bind(&ts)
                    .bind(&expires).bind(&source.id).bind(&job.source_job_id)
                    .execute(&mut *tx)
                    .await?;
                    rebuild.insert(cid);
                    touched_keys.insert(key.clone());
                    changed.push((job.source_job_id.clone(), key));
                    stats.updated += 1;
                }
                None => {
                    let cid = new_canonical(&mut tx, &job, &ts).await?;
                    let raw_data = pre_raw.unwrap_or_else(|| job.raw.to_string());
                    sqlx::query(
                        "INSERT INTO source_jobs (source_id, source_job_id, source_url, canonical_job_id, raw_data,
                           fetched_at, source_kind, job, content_hash, company_key, title_key, first_seen, expires_at)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&source.id).bind(&job.source_job_id).bind(&job.source_url).bind(&cid)
                    .bind(&raw_data).bind(&ts).bind(source.kind.as_str()).bind(&json)
                    .bind(&hash).bind(&key.0).bind(&key.1).bind(&ts).bind(&expires)
                    .execute(&mut *tx)
                    .await?;
                    rebuild.insert(cid);
                    touched_keys.insert(key.clone());
                    changed.push((job.source_job_id.clone(), key));
                    stats.new += 1;
                }
            }
        }

        if let Some(ids) = &complete_ids {
            let live: Vec<(String, String, String, String)> = sqlx::query_as(LISTINGS_OF_SOURCE)
                .bind(&source.id)
                .fetch_all(&mut *tx)
                .await?;
            let absent: Vec<_> = live.iter().filter(|r| !ids.contains(&r.0)).collect();
            if ids.is_empty() || absent.len() * 2 > live.len() {
                stats.held = absent.len() as u32;
            } else {
                for (sjid, cid, ck, tk) in absent {
                    mark_gone(&mut tx, &source.id, sjid, "absent", &ts).await?;
                    rebuild.insert(cid.clone());
                    touched_keys.insert((ck.clone(), tk.clone()));
                    stats.closed += 1;
                }
            }
        }

        let stale_before = (now - chrono::Duration::days(STALE_AFTER_DAYS)).to_rfc3339();
        let expired: Vec<(String, String, String, String, String, String)> =
            sqlx::query_as(OUTDATED_LISTINGS)
                .bind(&ts)
                .bind(&stale_before)
                .fetch_all(&mut *tx)
                .await?;
        for (sid, sjid, cid, ck, tk, reason) in expired {
            mark_gone(&mut tx, &sid, &sjid, &reason, &ts).await?;
            rebuild.insert(cid);
            touched_keys.insert((ck, tk));
            stats.closed += 1;
        }

        let mut ambiguous_keys = BTreeSet::new();
        let mut merged = BTreeMap::new();
        for key in &touched_keys {
            if !recluster(&mut tx, key, &ts, &mut rebuild, &mut merged).await? {
                ambiguous_keys.insert(key.clone());
            }
        }
        for cid in &rebuild {
            rebuild_canonical(&mut tx, cid, &ts).await?;
        }
        for (from, into) in &merged {
            record_merge(&mut tx, from, into, &ts).await?;
        }

        for (source_job_id, key) in &changed {
            let sources: i64 = sqlx::query_scalar(SOURCES_OF_LISTING)
                .bind(&source.id)
                .bind(source_job_id)
                .fetch_one(&mut *tx)
                .await?;
            if sources > 1 {
                stats.merged += 1;
            }
            if ambiguous_keys.contains(key) {
                stats.ambiguous += 1;
            }
        }

        sqlx::query(
            "INSERT INTO ingestion_runs (source_id, started_at, completed_at, status, jobs_fetched, jobs_new,
               jobs_updated, jobs_unchanged, jobs_skipped, jobs_merged, jobs_ambiguous, jobs_closed,
               jobs_reopened, jobs_held)
             VALUES (?, ?, ?, 'completed', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&source.id).bind(&ts).bind(Utc::now().to_rfc3339()).bind(stats.fetched)
        .bind(stats.new).bind(stats.updated).bind(stats.unchanged).bind(stats.skipped)
        .bind(stats.merged).bind(stats.ambiguous).bind(stats.closed).bind(stats.reopened)
        .bind(stats.held)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(stats)
    }

    pub async fn live_raw(
        &self,
        source_id: &str,
    ) -> anyhow::Result<HashMap<String, serde_json::Value>> {
        const PAGE: i64 = 500;
        let mut out = HashMap::new();
        let mut cursor = String::new();
        loop {
            let rows: Vec<(String, String)> = sqlx::query_as(LIVE_RAW_PAGE)
                .bind(source_id)
                .bind(&cursor)
                .bind(PAGE)
                .fetch_all(&self.read_pool)
                .await?;
            let done = (rows.len() as i64) < PAGE;
            if let Some((last_id, _)) = rows.last() {
                cursor = last_id.clone();
            }
            for (id, raw) in rows {
                if let Ok(parsed) = serde_json::from_str(&raw) {
                    out.insert(id, parsed);
                }
            }
            if done {
                return Ok(out);
            }
        }
    }

    pub async fn live_raw_ids(
        &self,
        source_id: &str,
        ids: &[String],
    ) -> anyhow::Result<HashMap<String, serde_json::Value>> {
        const CHUNK: usize = 500;
        let mut out = HashMap::new();
        for chunk in ids.chunks(CHUNK) {
            let rows: Vec<(String, String)> = sqlx::query_as(LIVE_RAW_BY_IDS)
                .bind(source_id)
                .bind(serde_json::to_string(chunk)?)
                .fetch_all(&self.read_pool)
                .await?;
            for (id, raw) in rows {
                if let Ok(parsed) = serde_json::from_str(&raw) {
                    out.insert(id, parsed);
                }
            }
        }
        Ok(out)
    }

    pub async fn record_failure(&self, source_id: &str, error: &str) -> anyhow::Result<()> {
        sqlx::query("INSERT INTO ingestion_runs (source_id, started_at, completed_at, status, error) VALUES (?, ?, ?, 'failed', ?)")
            .bind(source_id).bind(now()).bind(now()).bind(error)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn search(
        &self,
        query: &str,
        country: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> anyhow::Result<Vec<Job>> {
        let filter = SearchFilter {
            q: query.to_string(),
            country: country.map(str::to_string),
            ..Default::default()
        };
        let ids: Vec<String> = self
            .search_page(&filter, limit, offset)
            .await?
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        Ok(self
            .get_in_order(&ids)
            .await?
            .into_iter()
            .flatten()
            .collect())
    }

    pub async fn search_count(&self, f: &SearchFilter) -> anyhow::Result<(u32, u32)> {
        let fts = f.fts();
        let sql = if fts.is_some() {
            concat!(
                "SELECT count(*), IFNULL(sum(all_words), 0) FROM (SELECT ",
                fts_all_words!(),
                " AS all_words",
                fts_from!(),
                search_filters!(),
                ")"
            )
        } else {
            concat!(
                "SELECT count(*), count(*) FROM (SELECT 1",
                list_from!(),
                search_filters!(),
                ")"
            )
        };
        let (total, full): (i64, i64) = f
            .bind(sqlx::query(sql), &fts)
            .fetch_one(&self.pool)
            .await
            .map(|r| (r.get(0), r.get(1)))?;
        Ok((total as u32, full as u32))
    }

    pub async fn search_candidates(&self, f: &SearchFilter) -> anyhow::Result<Vec<Candidate>> {
        let fts = f.fts();
        let sql = if fts.is_some() {
            concat!(
                "SELECT c.id, c.eligibility, ",
                fts_all_words!(),
                " AS all_words",
                fts_from!(),
                search_filters!(),
                fts_order!()
            )
        } else {
            concat!(
                "SELECT c.id, c.eligibility, 1 AS all_words",
                list_from!(),
                search_filters!(),
                list_order!()
            )
        };
        let mut query = f.bind(sqlx::query(sql), &fts);
        if fts.is_some() {
            query = query.bind(f.any_word).bind(f.newest);
        }
        query
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| {
                Ok(Candidate {
                    id: r.get("id"),
                    partial: !r.get::<bool, _>("all_words"),
                    eligibility: r.get("eligibility"),
                })
            })
            .collect()
    }

    pub async fn search_page(
        &self,
        f: &SearchFilter,
        limit: u32,
        offset: u32,
    ) -> anyhow::Result<Vec<(String, bool)>> {
        let fts = f.fts();
        let sql = if fts.is_some() {
            concat!(
                "SELECT c.id, ",
                fts_all_words!(),
                " AS all_words",
                fts_from!(),
                search_filters!(),
                fts_order!(),
                " LIMIT ?11 OFFSET ?12"
            )
        } else {
            concat!(
                "SELECT c.id, 1 AS all_words",
                list_from!(),
                search_filters!(),
                list_order!(),
                " LIMIT ?11 OFFSET ?12"
            )
        };
        f.bind(sqlx::query(sql), &fts)
            .bind(f.any_word)
            .bind(f.newest)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| Ok((r.get("id"), !r.try_get::<bool, _>("all_words")?)))
            .collect()
    }

    pub async fn search_page_all_words(
        &self,
        f: &SearchFilter,
        limit: u32,
        offset: u32,
    ) -> anyhow::Result<Vec<(String, bool)>> {
        let fts = f.fts();
        if fts.is_none() {
            return self.search_page(f, limit, offset).await;
        }
        let sql = concat!(
            "SELECT c.id",
            fts_from_all_words!(),
            search_filters!(),
            fts_order_all_words!(),
            " LIMIT ?11 OFFSET ?12"
        );
        Ok(f.bind(sqlx::query(sql), &fts)
            .bind(f.any_word)
            .bind(f.newest)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| (r.get("id"), false))
            .collect())
    }

    pub async fn get_in_order(&self, ids: &[String]) -> anyhow::Result<Vec<Option<Job>>> {
        let mut found: std::collections::HashMap<String, Job> = self
            .get(ids)
            .await?
            .into_iter()
            .map(|j| (j.id.clone(), j))
            .collect();
        Ok(ids.iter().map(|id| found.remove(id)).collect())
    }

    pub async fn role_questions(
        &self,
        model: &str,
        limit: usize,
        escalate_below: Option<f64>,
    ) -> anyhow::Result<RoleQuestions> {
        const CHUNK: usize = 2000;
        let ids = self.active_job_ids().await?;
        let threshold = escalate_below.filter(|&t| t < 1.0);
        let mut seen = BTreeSet::new();
        let mut questions = RoleQuestions::default();
        for chunk in ids.chunks(CHUNK) {
            if questions.ask.len() == limit {
                break;
            }
            let by_id: HashMap<String, String> = sqlx::query_as(ACTIVE_JOBS_BY_IDS)
                .bind(serde_json::to_string(chunk)?)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .collect();
            let mut parsed = Vec::with_capacity(by_id.len());
            for id in chunk {
                let Some(job) = by_id.get(id) else {
                    continue;
                };
                let job: NewJob = serde_json::from_str(job)?;
                let key = classify::answer_key(&job);
                parsed.push((key, job));
            }
            let mut keys: Vec<&str> = parsed.iter().map(|(k, _)| k.as_str()).collect();
            keys.sort_unstable();
            keys.dedup();
            let stored: HashMap<String, (String, String)> =
                sqlx::query_as::<_, (String, String, String)>(ROLE_ANSWER_MODELS_BY_KEYS)
                    .bind(serde_json::to_string(&keys)?)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(|(k, m, a)| (k, (m, a)))
                    .collect();
            for (key, job) in parsed {
                if questions.ask.len() == limit {
                    break;
                }
                if !seen.insert(key.clone()) {
                    continue;
                }
                match (stored.get(&key), threshold) {
                    (Some((m, _)), _) if m == model => continue,
                    (Some((m, answer)), Some(t)) if m.starts_with(role_model::LOCAL_PREFIX) => {
                        let a: classify::RoleAnswer = serde_json::from_str(answer)?;
                        if a.confidence >= t {
                            questions.local_kept += 1;
                            continue;
                        }
                    }
                    _ => {}
                }
                questions.ask.push((key, classify::model_state(&job)));
            }
        }
        Ok(questions)
    }

    pub async fn enrich_roles_local(
        &self,
        model: &LocalRoleModel,
        limit: usize,
    ) -> anyhow::Result<LocalEnrichReport> {
        const CHUNK: usize = 2000;
        let ids = self.active_job_ids().await?;
        let mut seen = BTreeSet::new();
        let mut asked = 0usize;
        let mut answered = 0usize;
        for chunk in ids.chunks(CHUNK) {
            if asked == limit {
                break;
            }
            let by_id: HashMap<String, String> = sqlx::query_as(ACTIVE_JOBS_BY_IDS)
                .bind(serde_json::to_string(chunk)?)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .collect();
            let mut parsed = Vec::with_capacity(by_id.len());
            for id in chunk {
                let Some(job) = by_id.get(id) else {
                    continue;
                };
                let job: NewJob = serde_json::from_str(job)?;
                let key = classify::answer_key(&job);
                parsed.push((key, job));
            }
            let mut keys: Vec<&str> = parsed.iter().map(|(k, _)| k.as_str()).collect();
            keys.sort_unstable();
            keys.dedup();
            let stored: HashMap<String, String> =
                sqlx::query_as::<_, (String, String, String)>(ROLE_ANSWER_MODELS_BY_KEYS)
                    .bind(serde_json::to_string(&keys)?)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(|(k, m, _)| (k, m))
                    .collect();
            let mut todo: Vec<(String, NewJob)> = Vec::new();
            for (key, job) in parsed {
                if asked + todo.len() == limit {
                    break;
                }
                let settled = stored.get(&key).is_some_and(|m| {
                    !m.starts_with(role_model::LOCAL_PREFIX) || m == model.model_id()
                });
                if !settled && seen.insert(key.clone()) {
                    todo.push((key, job));
                }
            }
            if !todo.is_empty() {
                let batch = predict_all(model, &todo);
                self.save_role_answers(&batch).await?;
                asked += todo.len();
                answered += batch.len();
            }
        }
        let mut report = LocalEnrichReport {
            model: model.model_id().to_string(),
            asked: asked as u32,
            answered: answered as u32,
            reclassified: 0,
        };
        if report.answered > 0 {
            report.reclassified = self.reclassify_active_roles().await?;
        }
        Ok(report)
    }

    async fn active_job_ids(&self) -> anyhow::Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM canonical_jobs WHERE status = 'active' ORDER BY first_seen DESC, id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn save_role_answers(
        &self,
        answers: &[(String, classify::RoleAnswer)],
    ) -> anyhow::Result<()> {
        if answers.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let ts = now();
        for (key, a) in answers {
            sqlx::query(
                "INSERT OR REPLACE INTO role_answers (key, model, answer, created_at) VALUES (?, ?, ?, ?)",
            )
            .bind(key)
            .bind(&a.model)
            .bind(serde_json::to_string(a)?)
            .bind(&ts)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn reclassify_active_roles(&self) -> anyhow::Result<u32> {
        const CHUNK: i64 = 2000;
        let mut changed = 0u32;
        let mut last_rowid = 0i64;
        loop {
            let rows: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(
                "SELECT rowid, id, job, role FROM canonical_jobs
                 WHERE rowid > ?1 AND status = 'active' ORDER BY rowid LIMIT ?2",
            )
            .bind(last_rowid)
            .bind(CHUNK)
            .fetch_all(&self.pool)
            .await?;
            if rows.is_empty() {
                return Ok(changed);
            }
            last_rowid = rows.last().expect("non-empty chunk").0;
            let parsed: Vec<(String, NewJob, String, Option<String>)> = rows
                .into_iter()
                .map(|(_, id, job, old)| {
                    let parsed: NewJob = serde_json::from_str(&job)?;
                    let key = classify::answer_key(&parsed);
                    Ok((id, parsed, key, old))
                })
                .collect::<anyhow::Result<_>>()?;
            let mut keys: Vec<&str> = parsed.iter().map(|(_, _, k, _)| k.as_str()).collect();
            keys.sort_unstable();
            keys.dedup();
            let cached: HashMap<String, classify::RoleAnswer> =
                sqlx::query_as::<_, (String, String)>(ROLE_ANSWERS_BY_KEYS)
                    .bind(serde_json::to_string(&keys)?)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(|(k, a)| Ok((k, serde_json::from_str(&a)?)))
                    .collect::<anyhow::Result<_>>()?;
            let mut updates = Vec::new();
            for (id, job, key, old) in parsed {
                let (role, role_bits) = role_cols(classify::classify_with(&job, cached.get(&key)))?;
                if role != old {
                    updates.push((id, role, role_bits));
                }
            }
            if !updates.is_empty() {
                let mut tx = self.pool.begin().await?;
                for (id, role, role_bits) in updates {
                    sqlx::query("UPDATE canonical_jobs SET role = ?, role_bits = ? WHERE id = ?")
                        .bind(&role)
                        .bind(role_bits)
                        .bind(&id)
                        .execute(&mut *tx)
                        .await?;
                    changed += 1;
                }
                tx.commit().await?;
            }
        }
    }

    pub async fn put_role_answers(
        &self,
        answers: &[(String, classify::RoleAnswer)],
    ) -> anyhow::Result<u32> {
        self.save_role_answers(answers).await?;
        self.reclassify_active_roles().await
    }

    pub async fn get(&self, ids: &[String]) -> anyhow::Result<Vec<Job>> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            job_cols!(),
            sources_col!(),
            " FROM canonical_jobs c WHERE c.id IN (SELECT value FROM json_each(?1))"
        ))
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_to_job).collect()
    }

    pub async fn source_ids(&self) -> anyhow::Result<Vec<String>> {
        Ok(
            sqlx::query_scalar("SELECT DISTINCT source_id FROM source_jobs ORDER BY source_id")
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn has_active_jobs(&self) -> anyhow::Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM canonical_jobs WHERE status = 'active')",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn counts(&self) -> anyhow::Result<Vec<(String, i64)>> {
        let rows = sqlx::query(SCOPE_COUNTS).fetch_all(&self.pool).await?;
        Ok(rows
            .iter()
            .map(|r| (r.get::<String, _>("scope"), r.get::<i64, _>("n")))
            .collect())
    }

    pub async fn source_eval(&self) -> anyhow::Result<SourceEvalRows> {
        let per_source = sqlx::query(
            "WITH live AS (SELECT * FROM source_jobs WHERE job IS NOT NULL AND status = 'live'),
                  shared AS (SELECT canonical_job_id FROM live GROUP BY canonical_job_id
                             HAVING count(DISTINCT source_id) > 1),
                  gone AS (SELECT source_id, count(*) AS n FROM source_jobs WHERE status = 'gone'
                           GROUP BY source_id)
             SELECT s.source_id,
               count(*) AS jobs,
               sum(json_extract(s.job, '$.eligibility.scope') != 'unknown') AS scope_known,
               sum(json_extract(s.job, '$.eligibility.evidence') LIKE 'unmapped%') AS unmapped,
               sum(json_extract(s.job, '$.eligibility.tz') IS NOT NULL) AS tz,
               sum(json_extract(s.job, '$.pay') IS NOT NULL) AS pay,
               sum(coalesce(json_extract(s.job, '$.pay.usdMonthMax'), json_extract(s.job, '$.pay.usdMonthMin')) IS NOT NULL) AS pay_usd,
               sum(json_extract(s.job, '$.postedAt') IS NOT NULL) AS posted,
               sum(length(coalesce(json_extract(s.job, '$.descriptionMd'), '')) > 0) AS described,
               sum(s.canonical_job_id IN (SELECT canonical_job_id FROM shared)) AS shared,
               coalesce(max(g.n), 0) AS gone
             FROM live s LEFT JOIN gone g ON g.source_id = s.source_id
             GROUP BY s.source_id ORDER BY jobs DESC",
        )
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(|r| SourceRow {
            source: r.get("source_id"),
            jobs: r.get("jobs"),
            scope_known: r.get("scope_known"),
            unmapped: r.get("unmapped"),
            tz: r.get("tz"),
            pay: r.get("pay"),
            pay_usd: r.get("pay_usd"),
            posted: r.get("posted"),
            described: r.get("described"),
            shared: r.get("shared"),
            gone: r.get("gone"),
        })
        .collect();

        let overlaps = sqlx::query(SOURCE_OVERLAPS)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| (r.get("a"), r.get("b"), r.get("n")))
            .collect();

        let conflicts = sqlx::query(
            "WITH multi AS (
               SELECT canonical_job_id FROM source_jobs
               WHERE status = 'live'
               GROUP BY canonical_job_id
               HAVING count(*) > 1
             )
             SELECT c.id, c.title, c.company,
               group_concat(s.source_id || '=' || json_extract(s.job, '$.eligibility.scope'), ', ') AS scopes
             FROM multi m
             JOIN canonical_jobs c ON c.id = m.canonical_job_id
             JOIN source_jobs s ON s.canonical_job_id = m.canonical_job_id
             WHERE s.job IS NOT NULL AND +s.status = 'live'
               AND json_extract(s.job, '$.eligibility.scope') != 'unknown'
             GROUP BY c.id
             HAVING count(DISTINCT json_extract(s.job, '$.eligibility.scope')) > 1
             ORDER BY c.id",
        )
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(|r| {
            (
                r.get::<String, _>("id"),
                format!("{} — {}", r.get::<String, _>("title"), r.get::<String, _>("company")),
                r.get::<String, _>("scopes"),
            )
        })
        .collect();

        let blocked_keys: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT 1 FROM source_jobs WHERE job IS NOT NULL AND status = 'live'
               GROUP BY company_key, title_key
               HAVING count(DISTINCT source_id) > 1 AND count(*) > count(DISTINCT source_id))",
        )
        .fetch_one(&self.pool)
        .await?;

        let (canonical_jobs, closed_jobs, source_jobs): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM canonical_jobs WHERE status = 'active'),
                    (SELECT count(*) FROM canonical_jobs WHERE status = 'closed'),
                    (SELECT count(*) FROM source_jobs WHERE status = 'live')",
        )
        .fetch_one(&self.pool)
        .await?;

        let last_runs = self.last_runs().await?;

        Ok(SourceEvalRows {
            canonical_jobs,
            closed_jobs,
            source_jobs,
            per_source,
            overlaps,
            conflicts,
            blocked_keys,
            last_runs,
        })
    }

    pub async fn source_health(&self) -> anyhow::Result<SourceHealthRows> {
        let live_counts = sqlx::query_as(
            "SELECT source_id, count(*) AS n FROM source_jobs
             WHERE status = 'live' AND job IS NOT NULL
             GROUP BY source_id ORDER BY n DESC, source_id",
        )
        .fetch_all(&self.pool)
        .await?;
        let last_runs = self.last_runs().await?;
        Ok(SourceHealthRows {
            live_counts,
            last_runs,
        })
    }

    async fn last_runs(&self) -> anyhow::Result<Vec<RunRow>> {
        Ok(sqlx::query(LAST_RUNS)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| RunRow {
                source: r.get("source_id"),
                at: r.get("started_at"),
                status: r.get("status"),
                error: r.get("error"),
                fetched: r.get("jobs_fetched"),
                new: r.get("jobs_new"),
                updated: r.get("jobs_updated"),
                unchanged: r.get("jobs_unchanged"),
                merged: r.get("jobs_merged"),
                ambiguous: r.get("jobs_ambiguous"),
                skipped: r.get("jobs_skipped"),
                closed: r.get("jobs_closed"),
                reopened: r.get("jobs_reopened"),
                held: r.get("jobs_held"),
            })
            .collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobStatus {
    Live,
    Closed { closed_at: Option<DateTime<Utc>> },
    Merged { into: String },
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    Rebuild,
    Merge,
    Classify,
    RoleBits,
    Derive,
}

impl std::fmt::Display for Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Pass::Rebuild => "rebuild",
            Pass::Merge => "merge (dedup::STAMP)",
            Pass::Classify => "classify (classify::STAMP)",
            Pass::RoleBits => "role bits",
            Pass::Derive => "derive (derived::STAMP)",
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemaMismatch {
    pub missing: Vec<i64>,
    pub unknown: Vec<i64>,
    pub changed: Vec<i64>,
}

#[derive(Debug)]
pub enum ReadOnlyError {
    Database(sqlx::Error),
    Schema(SchemaMismatch),
    Pending(Pass),
}

impl std::fmt::Display for ReadOnlyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadOnlyError::Database(e) => write!(f, "opening the database read-only: {e}"),
            ReadOnlyError::Schema(m) => write!(
                f,
                "the database's migrations differ from this binary's (missing {:?}, unknown {:?}, changed {:?}); \
                 open it once with a writable loker of this version",
                m.missing, m.unknown, m.changed
            ),
            ReadOnlyError::Pending(pass) => write!(
                f,
                "jobs in the database still wait for this binary's {pass} pass; \
                 open it once with a writable loker of this version"
            ),
        }
    }
}

impl std::error::Error for ReadOnlyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadOnlyError::Database(e) => Some(e),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for ReadOnlyError {
    fn from(e: sqlx::Error) -> Self {
        ReadOnlyError::Database(e)
    }
}

pub struct SourceHealthRows {
    pub live_counts: Vec<(String, i64)>,
    pub last_runs: Vec<RunRow>,
}

pub struct SourceEvalRows {
    pub canonical_jobs: i64,
    pub closed_jobs: i64,
    pub source_jobs: i64,
    pub per_source: Vec<SourceRow>,
    pub overlaps: Vec<(String, String, i64)>,
    pub conflicts: Vec<(String, String, String)>,
    pub blocked_keys: i64,
    pub last_runs: Vec<RunRow>,
}

pub struct SourceRow {
    pub source: String,
    pub jobs: i64,
    pub scope_known: i64,
    pub unmapped: i64,
    pub tz: i64,
    pub pay: i64,
    pub pay_usd: i64,
    pub posted: i64,
    pub described: i64,
    pub shared: i64,
    pub gone: i64,
}

pub struct RunRow {
    pub source: String,
    pub at: String,
    pub status: String,
    pub error: Option<String>,
    pub fetched: Option<i64>,
    pub new: Option<i64>,
    pub updated: Option<i64>,
    pub unchanged: Option<i64>,
    pub merged: Option<i64>,
    pub ambiguous: Option<i64>,
    pub skipped: Option<i64>,
    pub closed: Option<i64>,
    pub reopened: Option<i64>,
    pub held: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct RoleQuestions {
    pub ask: Vec<(String, serde_json::Value)>,
    pub local_kept: u32,
}

#[derive(Debug, Clone, Default)]
pub struct LocalEnrichReport {
    pub model: String,
    pub asked: u32,
    pub answered: u32,
    pub reclassified: u32,
}

const PREDICT_CHUNK: usize = 64;

fn predict_all(
    model: &LocalRoleModel,
    jobs: &[(String, NewJob)],
) -> Vec<(String, classify::RoleAnswer)> {
    let one = |chunk: &[(String, NewJob)]| -> Vec<(String, classify::RoleAnswer)> {
        chunk
            .iter()
            .map(|(key, job)| (key.clone(), model.predict(job).answer))
            .collect()
    };
    if jobs.len() <= PREDICT_CHUNK {
        return one(jobs);
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let size = jobs.len().div_ceil(threads).max(PREDICT_CHUNK);
    std::thread::scope(|s| {
        let handles: Vec<_> = jobs.chunks(size).map(|c| s.spawn(move || one(c))).collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("role prediction thread"))
            .collect()
    })
}

async fn recluster(
    conn: &mut SqliteConnection,
    key: &(String, String),
    ts: &str,
    rebuild: &mut BTreeSet<String>,
    merged: &mut BTreeMap<String, String>,
) -> anyhow::Result<bool> {
    let members: Vec<Member> = sqlx::query_as::<_, (String, String, String)>(LISTINGS_OF_KEY)
        .bind(&key.0)
        .bind(&key.1)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .map(|(source_id, source_job_id, canonical_id)| Member {
            source_id,
            source_job_id,
            canonical_id,
        })
        .collect();
    let plan = dedup::cluster(key, &members);
    match &plan {
        Plan::Keep => {}
        Plan::Merge { into, moves } => {
            for m in moves.iter().map(|&i| &members[i]) {
                relink(conn, &m.source_id, &m.source_job_id, into).await?;
                rebuild.insert(m.canonical_id.clone());
                merged.insert(m.canonical_id.clone(), into.clone());
            }
            rebuild.insert(into.clone());
        }
        Plan::Split { evict } => {
            for m in evict.iter().map(|&i| &members[i]) {
                let job = load_job(conn, &m.source_id, &m.source_job_id).await?;
                let fresh = new_canonical(conn, &job, ts).await?;
                relink(conn, &m.source_id, &m.source_job_id, &fresh).await?;
                rebuild.insert(m.canonical_id.clone());
                rebuild.insert(fresh);
            }
        }
    }
    Ok(!plan.is_ambiguous())
}

async fn record_merge(
    conn: &mut SqliteConnection,
    from: &str,
    into: &str,
    ts: &str,
) -> anyhow::Result<()> {
    sqlx::query(RECORD_MERGE)
        .bind(from)
        .bind(into)
        .bind(ts)
        .execute(&mut *conn)
        .await?;
    sqlx::query(REPOINT_MERGES)
        .bind(from)
        .bind(into)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn mark_gone(
    conn: &mut SqliteConnection,
    sid: &str,
    sjid: &str,
    reason: &str,
    ts: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE source_jobs SET status = 'gone', gone_at = ?, gone_reason = ?
         WHERE source_id = ? AND source_job_id = ?",
    )
    .bind(ts)
    .bind(reason)
    .bind(sid)
    .bind(sjid)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn relink(
    conn: &mut SqliteConnection,
    sid: &str,
    sjid: &str,
    cid: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE source_jobs SET canonical_job_id = ? WHERE source_id = ? AND source_job_id = ?",
    )
    .bind(cid)
    .bind(sid)
    .bind(sjid)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn load_job(conn: &mut SqliteConnection, sid: &str, sjid: &str) -> anyhow::Result<NewJob> {
    let json: String =
        sqlx::query_scalar("SELECT job FROM source_jobs WHERE source_id = ? AND source_job_id = ?")
            .bind(sid)
            .bind(sjid)
            .fetch_one(&mut *conn)
            .await?;
    Ok(serde_json::from_str(&json)?)
}

async fn new_canonical(
    conn: &mut SqliteConnection,
    job: &NewJob,
    ts: &str,
) -> anyhow::Result<String> {
    let seed = format!("{}\n{}", job.source_id, job.source_job_id);
    let mut id = job_id(&seed);
    let mut n = 0;
    while sqlx::query_scalar::<_, i64>("SELECT count(*) FROM canonical_jobs WHERE id = ?")
        .bind(&id)
        .fetch_one(&mut *conn)
        .await?
        > 0
    {
        n += 1;
        id = job_id(&format!("{seed}\n{n}"));
    }
    sqlx::query("DELETE FROM merged_jobs WHERE id = ?")
        .bind(&id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO canonical_jobs (id, job, content_hash, first_seen, last_seen, merge_stamp)
         VALUES (?, ?, '', ?, ?, ?)",
    )
    .bind(&id)
    .bind(serde_json::to_string(job)?)
    .bind(ts)
    .bind(ts)
    .bind(*dedup::STAMP)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

async fn rebuild_canonical(conn: &mut SqliteConnection, cid: &str, ts: &str) -> anyhow::Result<()> {
    let rows: Vec<(String, String, String, Option<String>, String)> = sqlx::query_as(
        "SELECT source_kind, source_id, source_job_id, job, status FROM source_jobs WHERE canonical_job_id = ?",
    )
    .bind(cid)
    .fetch_all(&mut *conn)
    .await?;
    if rows.is_empty() {
        drop_fts(&mut *conn, cid).await?;
        sqlx::query("DELETE FROM canonical_jobs WHERE id = ?")
            .bind(cid)
            .execute(&mut *conn)
            .await?;
        return Ok(());
    }
    let linked = rows
        .into_iter()
        .map(|(kind, source_id, source_job_id, job, status)| {
            Ok(Linked {
                kind: if kind == "employer" {
                    SourceKind::Employer
                } else {
                    SourceKind::Aggregator
                },
                source_id,
                source_job_id,
                job: job.map(|j| serde_json::from_str(&j)).transpose()?,
                live: status == "live",
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let Some(dedup::Resolved { job: m, active }) = dedup::resolve(linked) else {
        return Ok(());
    };
    let status = if active { "active" } else { "closed" };

    let job = serde_json::to_string(&m)?;
    let hash = content_hash(&[status, &job]);
    let (current, closed_at): (String, Option<String>) =
        sqlx::query_as("SELECT content_hash, closed_at FROM canonical_jobs WHERE id = ?")
            .bind(cid)
            .fetch_one(&mut *conn)
            .await?;
    if current == hash {
        return Ok(());
    }
    let closed_at = (!active).then(|| closed_at.unwrap_or_else(|| ts.to_string()));
    let (role, role_bits) = role_of(&mut *conn, &m).await?;
    sqlx::query(
        "UPDATE canonical_jobs SET job = ?, content_hash = ?, last_seen = ?, status = ?, closed_at = ?,
           role = ?, role_bits = ?, role_stamp = ?
         WHERE id = ?",
    )
    .bind(&job)
    .bind(&hash)
    .bind(ts)
    .bind(status)
    .bind(&closed_at)
    .bind(role)
    .bind(role_bits)
    .bind(classify::STAMP)
    .bind(cid)
    .execute(&mut *conn)
    .await?;
    DerivedCols::of(&m)?.write(&mut *conn, cid).await?;
    let kept = drop_fts(&mut *conn, cid).await?;
    let rowid = sqlx::query(
        "INSERT INTO jobs_fts (rowid, job_id, title, company, description) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(kept)
    .bind(cid)
    .bind(&m.title)
    .bind(&m.company)
    .bind(&m.description_md)
    .execute(&mut *conn)
    .await?
    .last_insert_rowid();
    sqlx::query("UPDATE canonical_jobs SET fts_rowid = ? WHERE id = ?")
        .bind(rowid)
        .bind(cid)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn drop_fts(conn: &mut SqliteConnection, cid: &str) -> anyhow::Result<Option<i64>> {
    let rowid: Option<i64> =
        sqlx::query_scalar("SELECT fts_rowid FROM canonical_jobs WHERE id = ?")
            .bind(cid)
            .fetch_optional(&mut *conn)
            .await?
            .flatten();
    if let Some(r) = rowid {
        sqlx::query("DELETE FROM jobs_fts WHERE rowid = ?")
            .bind(r)
            .execute(&mut *conn)
            .await?;
    }
    Ok(rowid)
}

async fn role_of(
    conn: &mut SqliteConnection,
    job: &NewJob,
) -> anyhow::Result<(Option<String>, i64)> {
    let answer: Option<String> =
        sqlx::query_scalar("SELECT answer FROM role_answers WHERE key = ?")
            .bind(classify::answer_key(job))
            .fetch_optional(&mut *conn)
            .await?;
    let answer: Option<classify::RoleAnswer> =
        answer.map(|a| serde_json::from_str(&a)).transpose()?;
    role_cols(classify::classify_with(job, answer.as_ref()))
}

fn role_cols(role: Option<JobRole>) -> anyhow::Result<(Option<String>, i64)> {
    Ok((
        role.as_ref().map(serde_json::to_string).transpose()?,
        role.as_ref().map_or(0, JobRole::bits),
    ))
}

fn plain<T: serde::Serialize>(value: &T) -> anyhow::Result<String> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(s) => Ok(s),
        other => anyhow::bail!("expected a string, got {other}"),
    }
}

struct PendingMerge {
    id: String,
    last_seen: String,
    content_hash: String,
    closed_at: Option<String>,
    fts_rowid: Option<i64>,
}

struct RawListing {
    kind: String,
    source_id: String,
    source_job_id: String,
    job: Option<String>,
    status: String,
}

enum MergeAction {
    StampOnly(String),
    Delete { id: String, fts_rowid: Option<i64> },
    Rewrite(Box<RewrittenJob>),
}

struct RewrittenJob {
    id: String,
    last_seen: String,
    job: String,
    hash: String,
    status: &'static str,
    closed_at: Option<String>,
    role: Option<String>,
    role_bits: i64,
    derived: DerivedCols,
    fts_rowid: Option<i64>,
    title: String,
    company: String,
    description_md: Option<String>,
}

fn plan_merge(
    p: &PendingMerge,
    listings: &[RawListing],
    roles: &HashMap<String, classify::RoleAnswer>,
) -> anyhow::Result<MergeAction> {
    if listings.is_empty() {
        return Ok(MergeAction::Delete {
            id: p.id.clone(),
            fts_rowid: p.fts_rowid,
        });
    }
    let linked = listings
        .iter()
        .map(|l| {
            Ok(Linked {
                kind: if l.kind == "employer" {
                    SourceKind::Employer
                } else {
                    SourceKind::Aggregator
                },
                source_id: l.source_id.clone(),
                source_job_id: l.source_job_id.clone(),
                job: l.job.as_deref().map(serde_json::from_str).transpose()?,
                live: l.status == "live",
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let Some(dedup::Resolved { job: m, active }) = dedup::resolve(linked) else {
        return Ok(MergeAction::StampOnly(p.id.clone()));
    };
    let status = if active { "active" } else { "closed" };
    let job = serde_json::to_string(&m)?;
    let hash = content_hash(&[status, &job]);
    if p.content_hash == hash {
        return Ok(MergeAction::StampOnly(p.id.clone()));
    }
    let closed_at = (!active).then(|| p.closed_at.clone().unwrap_or_else(|| p.last_seen.clone()));
    let (role, role_bits) = role_cols(classify::classify_with(
        &m,
        roles.get(&classify::answer_key(&m)),
    ))?;
    let derived = DerivedCols::of(&m)?;
    Ok(MergeAction::Rewrite(Box::new(RewrittenJob {
        id: p.id.clone(),
        last_seen: p.last_seen.clone(),
        job,
        hash,
        status,
        closed_at,
        role,
        role_bits,
        derived,
        fts_rowid: p.fts_rowid,
        title: m.title,
        company: m.company,
        description_md: m.description_md,
    })))
}

struct DerivedCols {
    eligibility: String,
    scope: String,
    posted: Option<String>,
    seniority: Option<String>,
    visa: Option<String>,
    experience: Option<String>,
    min_years: Option<i64>,
}

impl DerivedCols {
    fn of(job: &NewJob) -> anyhow::Result<Self> {
        let d = derived::derive(job);
        Ok(Self {
            eligibility: serde_json::to_string(&job.eligibility)?,
            scope: plain(&job.eligibility.scope())?,
            posted: job.posted_at.as_ref().map(plain).transpose()?,
            seniority: d.seniority.as_ref().map(plain).transpose()?,
            visa: d.visa.as_ref().map(serde_json::to_string).transpose()?,
            min_years: d.experience.as_ref().map(|e| i64::from(e.min_years)),
            experience: d
                .experience
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        })
    }

    async fn write(&self, conn: &mut SqliteConnection, id: &str) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE canonical_jobs SET eligibility = ?, scope = ?, posted = ?, seniority = ?, visa = ?,
               experience = ?, min_years = ?, derived_stamp = ? WHERE id = ?",
        )
        .bind(&self.eligibility)
        .bind(&self.scope)
        .bind(&self.posted)
        .bind(&self.seniority)
        .bind(&self.visa)
        .bind(&self.experience)
        .bind(self.min_years)
        .bind(*derived::STAMP)
        .bind(id)
        .execute(conn)
        .await?;
        Ok(())
    }
}

fn row_to_job(r: &sqlx::sqlite::SqliteRow) -> anyhow::Result<Job> {
    let parse_ts = |s: String| -> anyhow::Result<DateTime<Utc>> {
        Ok(DateTime::parse_from_rfc3339(&s)?.with_timezone(&Utc))
    };
    let mut sources: Vec<JobSource> = serde_json::from_str(&r.get::<String, _>("sources"))?;
    sources.sort_by(|a, b| a.source.cmp(&b.source));
    let m: NewJob = serde_json::from_str(&r.get::<String, _>("job"))?;
    let column = |name: &str| r.get::<Option<String>, _>(name);
    Ok(Job {
        id: r.get("id"),
        seniority: column("seniority")
            .map(|s| serde_json::from_value(serde_json::Value::String(s)))
            .transpose()?,
        title: m.title,
        company: m.company,
        company_logo: m.company_logo,
        employment_type: m.employment_type,
        eligibility: m.eligibility,
        pay: m.pay,
        visa: column("visa")
            .map(|v| serde_json::from_str(&v))
            .transpose()?,
        experience: column("experience")
            .map(|e| serde_json::from_str(&e))
            .transpose()?,
        tech_tags: m.tech_tags,
        url: m.apply_url.unwrap_or(m.canonical_url),
        posted_at: m.posted_at,
        first_seen: parse_ts(r.get("first_seen"))?,
        status: r.get("status"),
        role: r
            .get::<Option<String>, _>("role")
            .map(|j| serde_json::from_str(&j))
            .transpose()?,
        sources,
    })
}

/// Quote every word so user input can never break FTS5 syntax.
fn fts_query(q: &str, any_word: bool) -> Option<String> {
    let terms: Vec<String> = q
        .split(|c: char| c.is_whitespace() || c == '\0')
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    let sep = if any_word { " OR " } else { " " };
    (!terms.is_empty()).then(|| terms.join(sep))
}

pub fn job_id(seed: &str) -> String {
    format!("j_{}", &blake3::hash(seed.as_bytes()).to_hex()[..10])
}

fn content_hash(parts: &[&str]) -> String {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(&[0]);
    }
    h.finalize().to_hex().to_string()
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

impl Store {
    pub async fn add_boards(&self, finder: &str, boards: &[Board]) -> anyhow::Result<u32> {
        let at = now();
        let mut tx = self.pool.begin().await?;
        let mut new = 0;
        for b in boards {
            let key = b.key();
            let added = sqlx::query(
                "INSERT INTO boards (key, ats, slug, first_found) VALUES (?, ?, ?, ?) ON CONFLICT (key) DO NOTHING",
            )
            .bind(&key)
            .bind(b.ats.as_str())
            .bind(&b.slug)
            .bind(&at)
            .execute(&mut *tx)
            .await?;
            new += added.rows_affected() as u32;
            sqlx::query(
                "INSERT INTO board_finds (key, finder, found_at) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
            )
            .bind(&key)
            .bind(finder)
            .bind(&at)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(new)
    }

    pub async fn finish_discovery(&self, finder: &str, found: u32) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO discovery_runs (finder, finished_at, found) VALUES (?, ?, ?)
             ON CONFLICT (finder) DO UPDATE SET finished_at = excluded.finished_at, found = excluded.found",
        )
        .bind(finder)
        .bind(now())
        .bind(found as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn discovered(&self, finder: &str) -> anyhow::Result<bool> {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM discovery_runs WHERE finder = ?")
            .bind(finder)
            .fetch_one(&self.pool)
            .await?;
        Ok(n > 0)
    }

    pub async fn boards_due(
        &self,
        checked_before: DateTime<Utc>,
        limit: Option<u32>,
    ) -> anyhow::Result<Vec<Board>> {
        let rows = sqlx::query(
            "SELECT ats, slug FROM boards WHERE status = 'unchecked' OR checked_at < ? \
             ORDER BY status <> 'unchecked', checked_at, first_found, key LIMIT ?",
        )
        .bind(checked_before.to_rfc3339())
        .bind(limit.map_or(-1, i64::from))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let ats = Ats::parse(r.get::<&str, _>("ats"))?;
                Board::new(ats, r.get("slug"))
            })
            .collect())
    }

    pub async fn record_board_fetch(&self, board: &Board, jobs: Option<u32>) -> anyhow::Result<()> {
        let jobs = jobs.map(i64::from);
        sqlx::query(
            "UPDATE boards SET status = CASE WHEN ? IS NULL THEN 'missing' WHEN status = 'private' THEN 'private' \
             WHEN ? > 0 THEN 'live' ELSE 'empty' END, jobs = ?, checked_at = ?, error = NULL WHERE key = ?",
        )
        .bind(jobs)
        .bind(jobs)
        .bind(jobs)
        .bind(now())
        .bind(board.key())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn live_boards(&self) -> anyhow::Result<Vec<(Board, Option<String>)>> {
        let rows = sqlx::query(
            "SELECT ats, slug, name FROM boards WHERE status = 'live' \
             ORDER BY checked_at IS NOT NULL, checked_at, first_found, key",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let board = Board::new(Ats::parse(r.get::<&str, _>("ats"))?, r.get("slug"))?;
                Some((board, r.get("name")))
            })
            .collect())
    }

    pub async fn search_exclusions(
        &self,
        finders: &[&str],
        per_ats: u32,
    ) -> anyhow::Result<Vec<Board>> {
        let rows = sqlx::query(
            "SELECT ats, slug FROM (SELECT b.ats, b.slug, row_number() OVER (PARTITION BY b.ats \
             ORDER BY s.key IS NULL, s.seen DESC, coalesce(b.jobs, 0) DESC, b.key) AS n \
             FROM boards b LEFT JOIN \
             (SELECT key, max(found_at) AS seen FROM board_finds \
              WHERE finder IN (SELECT value FROM json_each(?)) GROUP BY key) s ON s.key = b.key \
             WHERE s.key IS NOT NULL OR b.status = 'live') WHERE n <= ? ORDER BY ats, n",
        )
        .bind(serde_json::to_string(finders)?)
        .bind(i64::from(per_ats))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .filter_map(|r| Board::new(Ats::parse(r.get::<&str, _>("ats"))?, r.get("slug")))
            .collect())
    }

    pub async fn record_board_check(
        &self,
        board: &Board,
        check: Result<&BoardCheck, &str>,
    ) -> anyhow::Result<()> {
        match check {
            Ok(c) => sqlx::query(
                "UPDATE boards SET slug = ?, status = ?, jobs = ?, name = ?, website = ?, checked_at = ?, error = NULL WHERE key = ?",
            )
            .bind(&c.slug)
            .bind(c.status.as_str())
            .bind(c.jobs.map(i64::from))
            .bind(c.company.as_ref().map(|c| c.name.as_str()))
            .bind(c.company.as_ref().and_then(|c| c.website.as_deref()))
            .bind(now())
            .bind(board.key())
            .execute(&self.pool)
            .await?,
            Err(e) => sqlx::query("UPDATE boards SET checked_at = ?, error = ? WHERE key = ?")
                .bind(now())
                .bind(e)
                .bind(board.key())
                .execute(&self.pool)
                .await?,
        };
        Ok(())
    }

    pub async fn board_counts(&self) -> anyhow::Result<Vec<(BoardStatus, bool, u32)>> {
        let rows = sqlx::query(
            "SELECT status, error IS NOT NULL AS failed, count(*) AS n FROM boards GROUP BY 1, 2",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let status = BoardStatus::parse(r.get::<&str, _>("status"))?;
                Some((status, r.get("failed"), r.get::<i64, _>("n") as u32))
            })
            .collect())
    }
}

#[cfg(test)]
mod plans {
    use super::*;

    #[tokio::test]
    async fn ingest_lookups_use_their_index_at_any_size() {
        let dir = std::env::temp_dir().join(format!("loker-plans-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir.join("loker.db")).await.unwrap();
        for (sql, index) in [
            (OUTDATED_LISTINGS, "source_jobs_expiry"),
            (OUTDATED_LISTINGS, "source_jobs_stale"),
            (SOURCES_OF_LISTING, "source_jobs_canonical"),
            (SOURCE_OVERLAPS, "source_jobs_canonical"),
            (LISTINGS_OF_KEY, "source_jobs_key"),
            (
                LISTINGS_OF_SOURCE,
                "source_jobs_live (status=? AND source_id=?)",
            ),
            (DERIVE_PENDING, "canonical_jobs_derived_stamp"),
            (MERGE_PENDING, "canonical_jobs_merge_stamp"),
            (LISTINGS_OF_CANONICALS, "source_jobs_canonical"),
            (CLASSIFY_PENDING, "canonical_jobs_role_stamp"),
            (REBUILD_PENDING, "canonical_jobs_unbuilt"),
            (ROLE_BITS_PENDING, "canonical_jobs_role_bits_unbuilt"),
            (
                ROLE_ANSWERS_BY_KEYS,
                "sqlite_autoindex_role_answers_1 (key=?)",
            ),
            (
                ROLE_ANSWER_MODELS_BY_KEYS,
                "sqlite_autoindex_role_answers_1 (key=?)",
            ),
            (
                LIVE_RAW_BY_IDS,
                "sqlite_autoindex_source_jobs_1 (source_id=? AND source_job_id=?)",
            ),
            (
                LIVE_RAW_PAGE,
                "sqlite_autoindex_source_jobs_1 (source_id=? AND source_job_id>?)",
            ),
            (
                ACTIVE_JOBS_BY_IDS,
                "sqlite_autoindex_canonical_jobs_1 (id=?)",
            ),
            (SCOPE_COUNTS, "COVERING INDEX canonical_jobs_listing"),
            (LAST_RUNS, "COVERING INDEX ingestion_runs_source"),
            (JOB_STATUS, "sqlite_autoindex_canonical_jobs_1 (id=?)"),
            (JOB_JSON, "sqlite_autoindex_canonical_jobs_1 (id=?)"),
            (MERGED_INTO, "sqlite_autoindex_merged_jobs_1 (id=?)"),
            (REPOINT_MERGES, "merged_jobs_into (into_id=?)"),
            (
                LISTING_OF_ID,
                "sqlite_autoindex_source_jobs_1 (source_id=? AND source_job_id=?)",
            ),
        ] {
            let partial_index_scan = format!("USING INDEX {index}");
            let plan: Vec<String> =
                sqlx::raw_sql(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                    .fetch_all(&store.pool)
                    .await
                    .unwrap()
                    .iter()
                    .map(|r| r.get("detail"))
                    .collect();
            assert!(
                plan.iter().any(|l| l.contains(index))
                    && !plan.iter().any(|l| {
                        l.starts_with("SCAN")
                            && !l.starts_with("SCAN json_each VIRTUAL TABLE")
                            && !(matches!(
                                index,
                                "canonical_jobs_unbuilt" | "canonical_jobs_role_bits_unbuilt"
                            ) && l.contains(&partial_index_scan))
                            && !(sql == LAST_RUNS
                                && (l == "SCAN m"
                                    || l.contains("USING COVERING INDEX ingestion_runs_source")))
                    }),
                "{sql}\n{plan:#?}"
            );
        }
        let plan: Vec<String> = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {LAST_COMPLETED_RUN}"
        )))
        .fetch_all(&store.pool)
        .await
        .unwrap()
        .iter()
        .map(|r| r.get("detail"))
        .collect();
        assert_eq!(plan, ["SCAN ingestion_runs"], "{LAST_COMPLETED_RUN}");
        let plan: Vec<String> = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {LIVE_SOURCES}"
        )))
        .fetch_all(&store.pool)
        .await
        .unwrap()
        .iter()
        .map(|r| r.get("detail"))
        .collect();
        assert!(
            plan.iter()
                .filter(|l| l.contains("source_jobs"))
                .all(|l| l.contains("COVERING INDEX source_jobs_live (status=?")),
            "{LIVE_SOURCES}\n{plan:#?}"
        );
    }
}
