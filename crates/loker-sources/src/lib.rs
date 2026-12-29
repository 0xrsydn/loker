pub mod ashby;
pub mod breezy;
pub mod commoncrawl;
pub mod dealls;
pub mod decisions;
pub mod discover;
pub mod glints;
pub mod greenhouse;
pub mod himalayas;
pub mod jobicy;
pub mod jsonld;
pub mod lever;
pub mod lokerid;
pub mod markup;
pub mod recruitee;
pub mod remoteok;
pub mod smartrecruiters;
pub mod websearch;
pub mod weworkremotely;
pub mod workable;
pub mod workable_board;
pub mod yc;

use loker_core::api::{
    CONTRACT_VERSION, Check, CheckStatus, Error, IngestAllReport, IngestOutcome, IngestParams,
    Result, SourceCheck, VerifyReport,
};
use loker_core::board::{Ats, Board};
use loker_core::eligibility_text;
use loker_core::model::{
    Eligibility, Elsewhere, IngestStats, NewJob, Scope, SourceKind, Workplace,
};
use loker_core::normalize;
use loker_core::normalize::eligibility_from_text;
use loker_core::store::{Batch, SourceMeta, Store};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde_json::Value;
use serde_json::value::RawValue;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Semaphore, SemaphorePermit};
use tokio::task::{Id, JoinError, JoinSet};
use tokio::time::Instant;

pub use decisions as jev;
pub use reqwest::Client as HttpClient;

pub const FETCHES_PER_HOST: usize = 4;
pub const HOST_START_GAP: Duration = Duration::from_millis(250);
pub const DEFAULT_MAX_IN_FLIGHT: usize = 16;
pub const INGEST_MAX_IN_FLIGHT: usize = 8;

pub const SOURCES: &[&str] = &[
    "himalayas",
    "jobicy",
    "remoteok",
    "weworkremotely",
    "workable",
    "ycombinator",
    "lokerid",
    "dealls",
    "glints",
    "greenhouse:<board>",
    "ashby:<board>",
    "breezy:<board>",
    "lever:<site>",
    "recruitee:<board>",
    "smartrecruiters:<company>",
    "workable:<account>",
    "jsonld:<url>",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Himalayas,
    Jobicy,
    RemoteOk,
    WeWorkRemotely,
    Workable,
    Ycombinator,
    LokerId,
    Dealls,
    Glints,
    Greenhouse(String),
    Ashby(String),
    Breezy(String),
    Lever(String),
    Recruitee(String),
    SmartRecruiters(String),
    WorkableBoard(String),
    JsonLd { host: String, path: String },
}

#[deny(clippy::wildcard_enum_match_arm)]
impl Source {
    pub fn parse(id: &str) -> Result<Self> {
        let bad = || {
            Error::Invalid(format!(
                "unknown source `{id}` (available: {})",
                SOURCES.join(", ")
            ))
        };
        let board = |b: &str| {
            loker_core::board::valid_slug(b)
                .then(|| b.to_string())
                .ok_or_else(bad)
        };
        match id.split_once(':') {
            None => match id {
                "himalayas" => Ok(Source::Himalayas),
                "jobicy" => Ok(Source::Jobicy),
                "remoteok" => Ok(Source::RemoteOk),
                "weworkremotely" => Ok(Source::WeWorkRemotely),
                "workable" => Ok(Source::Workable),
                "ycombinator" => Ok(Source::Ycombinator),
                "lokerid" => Ok(Source::LokerId),
                "dealls" => Ok(Source::Dealls),
                "glints" => Ok(Source::Glints),
                _ => Err(bad()),
            },
            Some(("greenhouse", b)) => Ok(Source::Greenhouse(board(b)?)),
            Some(("ashby", b)) => Ok(Source::Ashby(board(b)?)),
            Some(("breezy", b)) => Ok(Source::Breezy(board(b)?)),
            Some(("lever", b)) => Ok(Source::Lever(board(b)?)),
            Some(("recruitee", b)) => Ok(Source::Recruitee(board(b)?)),
            Some(("smartrecruiters", b)) => Ok(Source::SmartRecruiters(board(b)?)),
            Some(("workable", b)) => Ok(Source::WorkableBoard(board(b)?)),
            Some(("jsonld", target)) => jsonld::parse_target(target)
                .map(|(host, path)| Source::JsonLd { host, path })
                .ok_or_else(bad),
            Some(_) => Err(bad()),
        }
    }

    pub fn id(&self) -> String {
        match self {
            Source::Himalayas => "himalayas".into(),
            Source::Jobicy => "jobicy".into(),
            Source::RemoteOk => "remoteok".into(),
            Source::WeWorkRemotely => weworkremotely::SOURCE_ID.into(),
            Source::Workable => workable::SOURCE_ID.into(),
            Source::Ycombinator => yc::SOURCE_ID.into(),
            Source::LokerId => lokerid::SOURCE_ID.into(),
            Source::Dealls => dealls::SOURCE_ID.into(),
            Source::Glints => glints::SOURCE_ID.into(),
            Source::Greenhouse(b) => format!("greenhouse:{}", b.to_lowercase()),
            Source::Ashby(b) => format!("ashby:{}", b.to_lowercase()),
            Source::Breezy(b) => format!("breezy:{}", b.to_lowercase()),
            Source::Lever(b) => format!("lever:{}", b.to_lowercase()),
            Source::Recruitee(b) => format!("recruitee:{}", b.to_lowercase()),
            Source::SmartRecruiters(b) => format!("smartrecruiters:{}", b.to_lowercase()),
            Source::WorkableBoard(b) => format!("workable:{}", b.to_lowercase()),
            Source::JsonLd { host, path } => jsonld::canonical_id(host, path),
        }
    }

    pub fn kind(&self) -> SourceKind {
        match self {
            Source::Greenhouse(_)
            | Source::Ashby(_)
            | Source::Breezy(_)
            | Source::Lever(_)
            | Source::Recruitee(_)
            | Source::SmartRecruiters(_)
            | Source::WorkableBoard(_)
            | Source::JsonLd { .. } => SourceKind::Employer,
            Source::Himalayas
            | Source::Jobicy
            | Source::RemoteOk
            | Source::WeWorkRemotely
            | Source::Workable
            | Source::Ycombinator
            | Source::LokerId
            | Source::Dealls
            | Source::Glints => SourceKind::Aggregator,
        }
    }

    pub fn posting_country(&self, raw: &Value) -> Option<String> {
        match self {
            Source::Breezy(_) => raw
                .pointer("/location/country/id")
                .or_else(|| raw.pointer("/locations/0/country/id"))
                .and_then(Value::as_str)
                .and_then(alpha2),
            Source::Lever(_) => raw.get("country").and_then(Value::as_str).and_then(alpha2),
            Source::Recruitee(_) => raw
                .get("country_code")
                .and_then(Value::as_str)
                .and_then(alpha2),
            Source::SmartRecruiters(_) => raw
                .pointer("/location/country")
                .and_then(Value::as_str)
                .and_then(alpha2),
            Source::WorkableBoard(_) => raw
                .pointer("/locations/0/countryCode")
                .and_then(Value::as_str)
                .and_then(alpha2),
            Source::Himalayas
            | Source::Jobicy
            | Source::RemoteOk
            | Source::WeWorkRemotely
            | Source::Workable
            | Source::Ycombinator
            | Source::LokerId
            | Source::Dealls
            | Source::Glints
            | Source::Greenhouse(_)
            | Source::Ashby(_)
            | Source::JsonLd { .. } => None,
        }
    }

    pub fn remote_only(&self) -> bool {
        match self {
            Source::Himalayas
            | Source::Jobicy
            | Source::RemoteOk
            | Source::WeWorkRemotely
            | Source::Workable => true,
            Source::Ycombinator
            | Source::LokerId
            | Source::Dealls
            | Source::Glints
            | Source::Greenhouse(_)
            | Source::Ashby(_)
            | Source::Breezy(_)
            | Source::Lever(_)
            | Source::Recruitee(_)
            | Source::SmartRecruiters(_)
            | Source::WorkableBoard(_)
            | Source::JsonLd { .. } => false,
        }
    }

    pub fn supports_country(&self) -> bool {
        match self {
            Source::Himalayas | Source::Workable => true,
            Source::Jobicy
            | Source::RemoteOk
            | Source::WeWorkRemotely
            | Source::Ycombinator
            | Source::LokerId
            | Source::Dealls
            | Source::Glints
            | Source::Greenhouse(_)
            | Source::Ashby(_)
            | Source::Breezy(_)
            | Source::Lever(_)
            | Source::Recruitee(_)
            | Source::SmartRecruiters(_)
            | Source::WorkableBoard(_)
            | Source::JsonLd { .. } => false,
        }
    }

    pub fn dated_by_age(&self) -> bool {
        match self {
            Source::Ycombinator => true,
            Source::Himalayas
            | Source::Jobicy
            | Source::RemoteOk
            | Source::WeWorkRemotely
            | Source::Workable
            | Source::LokerId
            | Source::Dealls
            | Source::Glints
            | Source::Greenhouse(_)
            | Source::Ashby(_)
            | Source::Breezy(_)
            | Source::Lever(_)
            | Source::Recruitee(_)
            | Source::SmartRecruiters(_)
            | Source::WorkableBoard(_)
            | Source::JsonLd { .. } => false,
        }
    }

    /// The id of a raw item, for sources whose fetch is the complete list of
    /// open jobs (a company's whole board). `None` for partial feeds, whose
    /// missing items mean nothing.
    pub fn complete_id(&self, raw: &Value) -> Option<Option<String>> {
        match self {
            Source::Greenhouse(_)
            | Source::Ashby(_)
            | Source::Breezy(_)
            | Source::Lever(_)
            | Source::Recruitee(_)
            | Source::SmartRecruiters(_) => Some(raw.get("id").and_then(as_string)),
            Source::WorkableBoard(_) => Some(raw.get("shortcode").and_then(as_string)),
            Source::JsonLd { .. } => Some(jsonld::complete_id(raw)),
            Source::Himalayas
            | Source::Jobicy
            | Source::RemoteOk
            | Source::WeWorkRemotely
            | Source::Workable
            | Source::Ycombinator
            | Source::LokerId
            | Source::Dealls
            | Source::Glints => None,
        }
    }

    pub fn host(&self) -> &str {
        match self {
            Source::Himalayas => "himalayas.app",
            Source::Jobicy => "jobicy.com",
            Source::RemoteOk => "remoteok.com",
            Source::WeWorkRemotely => "weworkremotely.com",
            Source::Workable => "jobs.workable.com",
            Source::Ycombinator => "www.ycombinator.com",
            Source::LokerId => "www.loker.id",
            Source::Dealls => "api.sejutacita.id",
            Source::Glints => "glints.com",
            Source::Greenhouse(_) => "boards-api.greenhouse.io",
            Source::Ashby(_) => "api.ashbyhq.com",
            Source::Breezy(_) => "breezy.hr",
            Source::Lever(_) => "api.lever.co",
            Source::Recruitee(_) => "recruitee.com",
            Source::SmartRecruiters(_) => "api.smartrecruiters.com",
            Source::WorkableBoard(_) => "apply.workable.com",
            Source::JsonLd { host, .. } => host.as_str(),
        }
    }

    async fn fetch_raw(
        &self,
        client: &HttpClient,
        p: &IngestParams,
        store: Option<&Store>,
    ) -> anyhow::Result<Vec<RawItem>> {
        let pages = p.pages.unwrap_or(3).clamp(1, 50);
        let values = |v: Vec<Value>| v.into_iter().map(RawItem::Value).collect();
        let json = |v: Vec<Box<RawValue>>| v.into_iter().map(RawItem::Json).collect();
        match self {
            Source::Himalayas => Ok(values(
                himalayas::fetch(client, pages, p.country.as_deref()).await?,
            )),
            Source::Jobicy => Ok(values(jobicy::fetch(client).await?)),
            Source::RemoteOk => Ok(values(remoteok::fetch(client).await?)),
            Source::WeWorkRemotely => Ok(values(weworkremotely::fetch(client).await?)),
            Source::Workable => Ok(values(
                workable::fetch(client, pages, p.country.as_deref()).await?,
            )),
            Source::Ycombinator => Ok(values(yc::fetch(client, pages).await?)),
            Source::LokerId => Ok(values(
                lokerid::fetch(
                    client,
                    pages,
                    store.is_none().then_some(lokerid::VERIFY_DETAILS),
                )
                .await?,
            )),
            Source::Dealls => Ok(values(
                dealls::fetch(
                    client,
                    pages,
                    store.is_none().then_some(dealls::DETAILS_WITHOUT_STORE),
                )
                .await?,
            )),
            Source::Glints => Ok(values(glints::fetch(client, pages, store).await?)),
            Source::Greenhouse(b) => Ok(json(greenhouse::fetch_raw(client, b).await?)),
            Source::Ashby(b) => Ok(json(ashby::fetch_raw(client, b).await?)),
            Source::Breezy(b) => Ok(values(breezy::fetch(client, b, &self.id(), store).await?)),
            Source::Lever(b) => Ok(json(lever::fetch_raw(client, b).await?)),
            Source::Recruitee(b) => Ok(json(recruitee::fetch_raw(client, b).await?)),
            Source::SmartRecruiters(b) => Ok(values(
                smartrecruiters::fetch(client, b, &self.id(), store).await?,
            )),
            Source::WorkableBoard(b) => Ok(json(workable_board::fetch_raw(client, b).await?)),
            Source::JsonLd { host, path } => Ok(values(
                jsonld::fetch(client, host, path, &self.id(), store).await?,
            )),
        }
    }

    fn transform(&self, raw: Value) -> anyhow::Result<NewJob> {
        let id = self.id();
        match self {
            Source::Himalayas => himalayas::transform(raw),
            Source::Jobicy => jobicy::transform(raw),
            Source::RemoteOk => remoteok::transform(raw),
            Source::WeWorkRemotely => weworkremotely::transform(raw),
            Source::Workable => workable::transform(raw),
            Source::Ycombinator => yc::transform(raw),
            Source::LokerId => lokerid::transform(raw),
            Source::Dealls => dealls::transform(raw),
            Source::Glints => glints::transform(raw),
            Source::Greenhouse(b) => greenhouse::transform(&id, b, raw),
            Source::Ashby(b) => ashby::transform(&id, b, raw),
            Source::Breezy(b) => breezy::transform(&id, b, raw),
            Source::Lever(b) => lever::transform(&id, b, raw),
            Source::Recruitee(b) => recruitee::transform(&id, b, raw),
            Source::SmartRecruiters(b) => smartrecruiters::transform(&id, b, raw),
            Source::WorkableBoard(b) => workable_board::transform(&id, b, raw),
            Source::JsonLd { host, .. } => jsonld::transform(&id, host, raw),
        }
    }
    pub fn board(&self) -> Option<Board> {
        match self {
            Source::Ashby(slug) => Board::new(Ats::Ashby, slug),
            Source::Breezy(slug) => Board::new(Ats::Breezy, slug),
            Source::Greenhouse(slug) => Board::new(Ats::Greenhouse, slug),
            Source::Lever(slug) => Board::new(Ats::Lever, slug),
            Source::Recruitee(slug) => Board::new(Ats::Recruitee, slug),
            Source::SmartRecruiters(slug) => Board::new(Ats::SmartRecruiters, slug),
            Source::WorkableBoard(slug) => Board::new(Ats::Workable, slug),
            Source::Himalayas
            | Source::Jobicy
            | Source::RemoteOk
            | Source::WeWorkRemotely
            | Source::Workable
            | Source::Ycombinator
            | Source::LokerId
            | Source::Dealls
            | Source::Glints
            | Source::JsonLd { .. } => None,
        }
    }
}

impl From<&Board> for Source {
    fn from(b: &Board) -> Self {
        match b.ats {
            Ats::Ashby => Source::Ashby(b.slug.clone()),
            Ats::Breezy => Source::Breezy(b.slug.clone()),
            Ats::Greenhouse => Source::Greenhouse(b.slug.clone()),
            Ats::Lever => Source::Lever(b.slug.clone()),
            Ats::Recruitee => Source::Recruitee(b.slug.clone()),
            Ats::SmartRecruiters => Source::SmartRecruiters(b.slug.clone()),
            Ats::Workable => Source::WorkableBoard(b.slug.clone()),
        }
    }
}

pub fn http_client() -> anyhow::Result<HttpClient> {
    let bundled = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der).ok());
    Ok(reqwest::Client::builder()
        .user_agent(concat!("loker/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(30))
        .tls_certs_merge(bundled)
        .build()?)
}

enum RawItem {
    Json(Box<RawValue>),
    Value(Value),
}

impl RawItem {
    fn into_value(self) -> anyhow::Result<Value> {
        match self {
            RawItem::Json(raw) => Ok(serde_json::from_str(raw.get())?),
            RawItem::Value(v) => Ok(v),
        }
    }
}

pub struct Fetched {
    pub source: Source,
    pub raw_count: u32,
    pub jobs: Vec<NewJob>,
    pub raw_json: Vec<String>,
    pub errors: Vec<String>,
    pub complete_ids: Option<BTreeSet<String>>,
}

pub async fn fetch_batch(
    client: &HttpClient,
    p: &IngestParams,
    store: Option<&Store>,
) -> Result<Fetched> {
    let source = Source::parse(&p.source)?;
    if p.country.is_some() && !source.supports_country() {
        return Err(Error::Invalid(format!(
            "`country` is not supported by {}",
            source.id()
        )));
    }
    for (set, field) in [
        (p.company.is_some(), "company"),
        (p.remote.is_some(), "remote"),
    ] {
        if set && source.kind() != SourceKind::Employer {
            return Err(Error::Invalid(format!(
                "`{field}` only applies to employer boards, not {}",
                source.id()
            )));
        }
    }
    let raw = source.fetch_raw(client, p, store).await?;
    let raw_count = raw.len() as u32;
    let mut complete_ids = source
        .complete_id(&Value::Null)
        .is_some()
        .then(BTreeSet::new);
    let mut jobs = Vec::with_capacity(raw.len());
    let mut raw_json = Vec::with_capacity(raw.len());
    let mut errors = Vec::new();
    for item in raw {
        let value = match item.into_value() {
            Ok(v) => v,
            Err(e) => {
                complete_ids = None;
                errors.push(format!("{e:#}"));
                continue;
            }
        };
        if let Some(ids) = &mut complete_ids {
            match source.complete_id(&value).flatten() {
                Some(id) => {
                    ids.insert(id);
                }
                None => complete_ids = None,
            }
        }
        match job_from_raw(&source, value, p.company.as_deref(), p.remote) {
            Ok(mut job) => {
                let raw_str = job.raw.to_string();
                job.raw = Value::Null;
                jobs.push(job);
                raw_json.push(raw_str);
            }
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    Ok(Fetched {
        source,
        raw_count,
        jobs,
        raw_json,
        errors,
        complete_ids,
    })
}

pub fn job_from_raw(
    source: &Source,
    raw: Value,
    company: Option<&str>,
    remote: Option<bool>,
) -> anyhow::Result<NewJob> {
    let posting_country = source.posting_country(&raw);
    let ashby_fallback = matches!(source, Source::Ashby(_))
        .then(|| ashby::fallback_postal_places(&raw))
        .flatten();
    let mut job = source.transform(raw)?;
    if let Some(name) = company {
        job.company = name.to_string();
    }
    if let Some(remote) = remote
        && job.eligibility.scope() == Scope::Unknown
    {
        let raw = job.eligibility.raw.clone().unwrap_or_default();
        job.eligibility = normalize::eligibility_from_text(&raw, Some(remote));
    }
    normalize::tidy(&mut job);
    let remote_board = source.remote_only() || remote == Some(true);
    let description = job.description_md.as_deref().unwrap_or("");
    loker_core::eligibility_text::narrow(&mut job.eligibility, description, remote_board);
    if job.eligibility.workplace == Workplace::Remote
        && !job.eligibility.names_places()
        && job.eligibility.elsewhere != Elsewhere::Open
    {
        if let Some(found) = ashby_fallback {
            job.eligibility.countries = found.countries;
            job.eligibility.regions = found.regions;
            let wider = eligibility_text::open_wider(description);
            job.eligibility.elsewhere = if wider {
                Elsewhere::Open
            } else {
                Elsewhere::NotStated
            };
            job.eligibility.confidence = 0.4;
            job.eligibility.evidence = Some(format!(
                "Ashby postalAddress lists {}; location does not name a place (may be the employer's address, not a limit)",
                found.labels.join(", ")
            ));
        } else if let Some(country) = posting_country {
            if names_a_place(job.eligibility.raw.as_deref().unwrap_or("")) {
                job.eligibility.countries = vec![country];
            } else if matches!(source, Source::Lever(_)) {
                job.eligibility.countries = vec![country.clone()];
                job.eligibility.elsewhere = if eligibility_text::open_wider(description) {
                    Elsewhere::Open
                } else {
                    Elsewhere::NotStated
                };
                job.eligibility.confidence = 0.4;
                job.eligibility.evidence = Some(format!(
                    "Lever country lists {country}; location does not name a place (may be the employer's country, not a limit)"
                ));
            }
        }
    }
    Ok(job)
}

struct HostTurns {
    slots: Semaphore,
    next_start: Mutex<Instant>,
    gap: Duration,
}

impl HostTurns {
    fn with_gap(gap: Duration) -> Self {
        Self {
            slots: Semaphore::new(FETCHES_PER_HOST),
            next_start: Mutex::new(Instant::now()),
            gap,
        }
    }

    async fn take(&self) -> Option<SemaphorePermit<'_>> {
        let slot = self.slots.acquire().await.ok();
        if !self.gap.is_zero() {
            let start = {
                let mut next = self.next_start.lock().await;
                let start = (*next).max(Instant::now());
                *next = start + self.gap;
                start
            };
            tokio::time::sleep_until(start).await;
        }
        slot
    }
}

struct HostQueue<T> {
    queue: VecDeque<(usize, T)>,
    in_flight: usize,
    turns: Arc<HostTurns>,
}

pub(crate) struct Paced<T, R, F> {
    hosts: Vec<HostQueue<T>>,
    next_host: usize,
    max_in_flight: usize,
    work: F,
    tasks: JoinSet<R>,
    meta: HashMap<Id, (usize, usize)>,
}

impl<T, R, F, Fut> Paced<T, R, F>
where
    R: Send + 'static,
    F: FnMut(T) -> Fut,
    Fut: Future<Output = R> + Send + 'static,
{
    pub(crate) fn start<H: Eq + std::hash::Hash>(
        items: Vec<T>,
        host: impl Fn(&T) -> H,
        work: F,
    ) -> Self {
        Self::start_bounded(items, DEFAULT_MAX_IN_FLIGHT, host, work)
    }

    pub(crate) fn start_bounded<H: Eq + std::hash::Hash>(
        items: Vec<T>,
        max_in_flight: usize,
        host: impl Fn(&T) -> H,
        work: F,
    ) -> Self {
        Self::start_with_gap(items, max_in_flight, HOST_START_GAP, host, work)
    }

    fn start_with_gap<H: Eq + std::hash::Hash>(
        items: Vec<T>,
        max_in_flight: usize,
        gap: Duration,
        host: impl Fn(&T) -> H,
        work: F,
    ) -> Self {
        let mut by_host: HashMap<H, usize> = HashMap::new();
        let mut hosts: Vec<HostQueue<T>> = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            let h = *by_host.entry(host(&item)).or_insert_with(|| {
                let idx = hosts.len();
                hosts.push(HostQueue {
                    queue: VecDeque::new(),
                    in_flight: 0,
                    turns: Arc::new(HostTurns::with_gap(gap)),
                });
                idx
            });
            hosts[h].queue.push_back((i, item));
        }
        let mut paced = Self {
            hosts,
            next_host: 0,
            max_in_flight: max_in_flight.max(1),
            work,
            tasks: JoinSet::new(),
            meta: HashMap::new(),
        };
        paced.fill();
        paced
    }

    fn fill(&mut self) {
        if self.hosts.is_empty() {
            return;
        }
        while self.tasks.len() < self.max_in_flight {
            let mut spawned = false;
            let n = self.hosts.len();
            for offset in 0..n {
                let h = (self.next_host + offset) % n;
                let host = &mut self.hosts[h];
                if host.in_flight >= FETCHES_PER_HOST {
                    continue;
                }
                let Some((idx, item)) = host.queue.pop_front() else {
                    continue;
                };
                host.in_flight += 1;
                let turns = host.turns.clone();
                let job = (self.work)(item);
                let task = self.tasks.spawn(async move {
                    let _slot = turns.take().await;
                    job.await
                });
                self.meta.insert(task.id(), (idx, h));
                self.next_host = (h + 1) % n;
                spawned = true;
                break;
            }
            if !spawned {
                break;
            }
        }
    }

    pub(crate) async fn next(&mut self) -> Option<(usize, std::result::Result<R, JoinError>)> {
        self.fill();
        let done = self.tasks.join_next_with_id().await?;
        let (idx, host_idx, out) = match done {
            Ok((id, done)) => {
                let (idx, h) = self.meta.remove(&id).expect("tracked task id");
                (idx, h, Ok(done))
            }
            Err(e) => {
                let (idx, h) = self.meta.remove(&e.id()).expect("tracked task id");
                (idx, h, Err(e))
            }
        };
        self.hosts[host_idx].in_flight -= 1;
        Some((idx, out))
    }
}

fn names_a_place(location: &str) -> bool {
    location
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| !w.is_empty() && !w.eq_ignore_ascii_case("remote"))
}

fn joined<T>(done: std::result::Result<Result<T>, JoinError>) -> Result<T> {
    done.unwrap_or_else(|e| Err(Error::Internal(anyhow::anyhow!("task failed: {e}"))))
}

type BoxFetchFuture = std::pin::Pin<Box<dyn Future<Output = Result<Fetched>> + Send>>;

fn fetch_all(
    client: &HttpClient,
    store: Option<&Store>,
    targets: Vec<IngestParams>,
    max_in_flight: usize,
) -> Paced<IngestParams, Result<Fetched>, impl FnMut(IngestParams) -> BoxFetchFuture> {
    let client = client.clone();
    let store = store.cloned();
    Paced::start_bounded(
        targets,
        max_in_flight,
        |p| {
            Source::parse(&p.source)
                .map(|s| s.host().to_string())
                .unwrap_or_default()
        },
        move |p| {
            let client = client.clone();
            let store = store.clone();
            Box::pin(async move { fetch_batch(&client, &p, store.as_ref()).await })
                as BoxFetchFuture
        },
    )
}

pub async fn ingest(
    store: &Store,
    client: &HttpClient,
    p: IngestParams,
    company_logos: bool,
) -> Result<IngestStats> {
    let fetched = fetch_batch(client, &p, Some(store)).await;
    store_fetched(store, &p.source, fetched, company_logos).await
}

async fn store_fetched(
    store: &Store,
    source: &str,
    fetched: Result<Fetched>,
    company_logos: bool,
) -> Result<IngestStats> {
    let source = Source::parse(source)?;
    let board = source.board();
    let f = match fetched {
        Ok(f) => f,
        Err(Error::Internal(e)) => {
            if let Some(board) = &board
                && not_found(&e)
            {
                store.record_board_fetch(board, None).await?;
            }
            store
                .record_failure(&source.id(), &format!("{e:#}"))
                .await?;
            return Err(Error::Internal(e));
        }
        Err(e) => return Err(e),
    };
    if let Some(board) = &board {
        store.record_board_fetch(board, Some(f.raw_count)).await?;
    }
    let meta = SourceMeta {
        id: source.id(),
        kind: source.kind(),
        dated_by_age: source.dated_by_age(),
    };
    for e in &f.errors {
        tracing::warn!(source = %meta.id, "skipping item: {e}");
    }
    let stats = store
        .ingest(Batch {
            source: meta.clone(),
            jobs: f.jobs,
            raw_json: f.raw_json,
            skipped: f.errors.len() as u32,
            complete_ids: f.complete_ids,
            now: chrono::Utc::now(),
            company_logos,
        })
        .await?;
    if stats.held > 0 {
        tracing::warn!(
            source = %meta.id,
            held = stats.held,
            "fetch looks truncated; not closing listings it is missing"
        );
    }
    Ok(stats)
}

pub async fn verify(client: &HttpClient, targets: Vec<IngestParams>) -> Result<VerifyReport> {
    if targets.is_empty() {
        return Err(Error::Invalid(
            "no sources to verify: add some to config.toml or name them".into(),
        ));
    }
    for params in &targets {
        Source::parse(&params.source)?;
    }
    let names: Vec<String> = targets.iter().map(|p| p.source.clone()).collect();
    let one_page = targets
        .into_iter()
        .map(|p| IngestParams {
            pages: Some(1),
            ..p
        })
        .collect();
    let mut checks: Vec<Option<SourceCheck>> = names.iter().map(|_| None).collect();
    let mut fetches = fetch_all(client, None, one_page, INGEST_MAX_IN_FLIGHT);
    while let Some((i, fetched)) = fetches.next().await {
        checks[i] = Some(match joined(fetched) {
            Ok(f) => check_fetch(&f, chrono::Utc::now()),
            Err(e) => SourceCheck {
                source: names[i].clone(),
                status: CheckStatus::Fail,
                fetched: 0,
                checks: vec![Check::new("fetch", CheckStatus::Fail, e.to_string())],
            },
        });
    }
    let sources: Vec<SourceCheck> = checks.into_iter().flatten().collect();
    Ok(VerifyReport {
        contract_version: CONTRACT_VERSION,
        ok: sources.iter().all(|s| s.status != CheckStatus::Fail),
        sources,
    })
}

pub async fn ingest_all(
    store: &Store,
    client: &HttpClient,
    sources: Vec<IngestParams>,
    company_logos: bool,
) -> Result<IngestAllReport> {
    if sources.is_empty() {
        return Err(Error::Invalid(
            "no enabled sources in config.toml (`loker config init` writes a starting one)".into(),
        ));
    }
    let names: Vec<String> = sources.iter().map(|p| p.source.clone()).collect();
    let mut outcomes: Vec<Option<IngestOutcome>> = names.iter().map(|_| None).collect();
    let mut fetches = fetch_all(client, Some(store), sources, INGEST_MAX_IN_FLIGHT);
    while let Some((i, fetched)) = fetches.next().await {
        let source = names[i].clone();
        let outcome = match store_fetched(store, &source, joined(fetched), company_logos).await {
            Ok(stats) => IngestOutcome {
                source,
                stats: Some(stats),
                error: None,
            },
            Err(e) => {
                tracing::warn!(%source, "ingest failed: {e}");
                IngestOutcome {
                    source,
                    stats: None,
                    error: Some(e.to_string()),
                }
            }
        };
        outcomes[i] = Some(outcome);
    }
    let outcomes: Vec<IngestOutcome> = outcomes.into_iter().flatten().collect();
    Ok(IngestAllReport {
        contract_version: CONTRACT_VERSION,
        ok: outcomes.iter().all(|o| o.error.is_none()),
        sources: outcomes,
        roles: None,
        notice: None,
    })
}

pub fn check_fetch(f: &Fetched, now: chrono::DateTime<chrono::Utc>) -> SourceCheck {
    use CheckStatus::*;
    let n = f.raw_count;
    let mut checks = Vec::new();
    let share = |k: usize| {
        if f.jobs.is_empty() {
            0.0
        } else {
            k as f64 / f.jobs.len() as f64
        }
    };

    checks.push(if n == 0 {
        Check::new("non_empty", Fail, "the source returned no items".into())
    } else {
        Check::new("non_empty", Pass, format!("{n} items"))
    });

    let failed = f.errors.len();
    let rate = if n == 0 {
        0.0
    } else {
        failed as f64 / n as f64
    };
    let first = f
        .errors
        .first()
        .map(|e| format!(": {e}"))
        .unwrap_or_default();
    checks.push(Check::new(
        "parse",
        if rate > 0.2 {
            Fail
        } else if failed > 0 {
            Warn
        } else {
            Pass
        },
        format!("{failed} of {n} items failed to parse{first}"),
    ));

    let mut seen = BTreeSet::new();
    let dups = f
        .jobs
        .iter()
        .filter(|j| !seen.insert(&j.source_job_id))
        .count();
    checks.push(Check::new(
        "unique_ids",
        if dups > 0 { Fail } else { Pass },
        format!("{dups} duplicate ids"),
    ));

    let bad: Vec<&NewJob> = f
        .jobs
        .iter()
        .filter(|j| {
            j.title.trim().is_empty()
                || j.company.trim().is_empty()
                || !(j.canonical_url.starts_with("https://")
                    || j.canonical_url.starts_with("http://"))
        })
        .collect();
    checks.push(Check::new(
        "required_fields",
        if bad.is_empty() { Pass } else { Fail },
        match bad.first() {
            Some(j) => format!(
                "{} jobs missing title, company or URL (e.g. id {})",
                bad.len(),
                j.source_job_id
            ),
            None => "title, company and URL on every job".into(),
        },
    ));

    if f.source.complete_id(&serde_json::Value::Null).is_some() {
        checks.push(match &f.complete_ids {
            Some(ids) if ids.len() as u32 == n => Check::new(
                "complete_ids",
                Pass,
                "every item has an id; closures are safe".into(),
            ),
            _ => Check::new(
                "complete_ids",
                Fail,
                "items without ids: listings missing from this source would never close".into(),
            ),
        });
    }

    let posted = f.jobs.iter().filter(|j| j.posted_at.is_some()).count();
    let future = f
        .jobs
        .iter()
        .filter(|j| {
            j.posted_at
                .is_some_and(|t| t > now + chrono::Duration::days(1))
        })
        .count();
    checks.push(Check::new(
        "posted_at",
        if future > 0 || (n > 0 && posted == 0) {
            Warn
        } else {
            Pass
        },
        format!(
            "{:.0}% dated, {future} in the future",
            share(posted) * 100.0
        ),
    ));

    let known = f
        .jobs
        .iter()
        .filter(|j| j.eligibility.scope() != loker_core::model::Scope::Unknown)
        .count();
    checks.push(Check::new(
        "eligibility",
        Pass,
        format!("{:.0}% with a known scope", share(known) * 100.0),
    ));

    let status = checks.iter().map(|c| c.status).max().unwrap_or(Pass);
    SourceCheck {
        source: f.source.id(),
        status,
        fetched: n,
        checks,
    }
}

const PATH_SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

fn segment(s: &str) -> String {
    utf8_percent_encode(s, PATH_SEGMENT).to_string()
}

fn url(default_base: &str, path: &str) -> String {
    match std::env::var("LOKER_FETCH_BASE") {
        Ok(base) if !base.is_empty() => format!("{}{path}", base.trim_end_matches('/')),
        _ => format!("{default_base}{path}"),
    }
}

async fn get_json(client: &HttpClient, url: &str) -> anyhow::Result<Value> {
    get_json_within(client, url, None).await
}

async fn get_json_within(
    client: &HttpClient,
    url: &str,
    timeout: Option<std::time::Duration>,
) -> anyhow::Result<Value> {
    use anyhow::Context;
    let body = get_text_within(client, url, timeout).await?;
    serde_json::from_str(&body).with_context(|| format!("GET {url}: not JSON"))
}

async fn get_json_unless_missing(client: &HttpClient, url: &str) -> anyhow::Result<Option<Value>> {
    match get_json(client, url).await {
        Ok(v) => Ok(Some(v)),
        Err(e) if not_found(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        == Some(reqwest::StatusCode::NOT_FOUND)
}

async fn get_text(client: &HttpClient, url: &str) -> anyhow::Result<String> {
    get_text_within(client, url, None).await
}

async fn get_text_within(
    client: &HttpClient,
    url: &str,
    timeout: Option<std::time::Duration>,
) -> anyhow::Result<String> {
    use anyhow::Context;
    const ATTEMPTS: u32 = 4;
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default();
    let mut attempt = 1;
    loop {
        wait_out_cooldown(&host).await;
        let mut req = client.get(url);
        if let Some(t) = timeout {
            req = req.timeout(t);
        }
        let backoff = Duration::from_secs(2u64.pow(attempt));
        let result = async {
            let resp = req.send().await?;
            if attempt < ATTEMPTS && slowed_down(resp.status()) {
                return Ok(Err(retry_after(resp.headers()).unwrap_or(backoff)));
            }
            resp.error_for_status()?.text().await.map(Ok)
        }
        .await;
        match result {
            Ok(Ok(v)) => return Ok(v),
            Ok(Err(wait)) => {
                let wait = wait.min(MAX_COOLDOWN);
                tracing::warn!(%url, attempt, "the host asked us to slow down; pausing it for {wait:?}");
                cool_down(&host, wait);
                attempt += 1;
            }
            Err(e) if attempt < ATTEMPTS && transient(&e) => {
                tracing::warn!(%url, attempt, "retrying after a network error: {e}");
                tokio::time::sleep(backoff).await;
                attempt += 1;
            }
            Err(e) => return Err(e).with_context(|| format!("GET {url}")),
        }
    }
}

async fn post_json(
    client: &HttpClient,
    url: &str,
    (header, value): (&str, &str),
    body: &Value,
    timeout: Duration,
) -> anyhow::Result<Value> {
    const ATTEMPTS: u32 = 3;
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_default();
    let mut attempt = 1;
    loop {
        wait_out_cooldown(&host).await;
        let sent = client
            .post(url)
            .header(header, value)
            .json(body)
            .timeout(timeout)
            .send()
            .await;
        let backoff = Duration::from_secs(2u64.pow(attempt));
        let retry = match sent {
            Ok(r) if r.status().is_success() => return Ok(r.json().await?),
            Ok(r) if slowed_down(r.status()) => {
                let status = r.status();
                let wait = retry_after(r.headers())
                    .unwrap_or(backoff)
                    .min(MAX_COOLDOWN);
                if attempt < ATTEMPTS {
                    tracing::warn!(%url, attempt, "the host asked us to slow down; pausing it for {wait:?}");
                    cool_down(&host, wait);
                    attempt += 1;
                    continue;
                }
                format!("HTTP {status}")
            }
            Ok(r) if r.status().is_server_error() => format!("HTTP {}", r.status()),
            Ok(r) => {
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                anyhow::bail!(
                    "HTTP {status}: {}",
                    text.chars().take(200).collect::<String>()
                );
            }
            Err(e) if transient(&e) => e.to_string(),
            Err(e) => return Err(e.into()),
        };
        if attempt == ATTEMPTS {
            anyhow::bail!("{retry} after {attempt} attempts");
        }
        tokio::time::sleep(backoff).await;
        attempt += 1;
    }
}

pub const MAX_COOLDOWN: Duration = Duration::from_secs(120);

static COOLDOWNS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Instant>>> =
    std::sync::LazyLock::new(Default::default);

fn slowed_down(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let secs: u64 = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(secs.max(1)))
}

fn cool_down(host: &str, wait: Duration) {
    let until = Instant::now() + wait;
    let mut all = COOLDOWNS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = all.entry(host.to_string()).or_insert(until);
    *entry = (*entry).max(until);
}

async fn wait_out_cooldown(host: &str) {
    let until = COOLDOWNS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(host)
        .copied();
    if let Some(until) = until {
        tokio::time::sleep_until(until).await;
    }
}

fn transient(e: &reqwest::Error) -> bool {
    !e.is_status() && (e.is_timeout() || e.is_connect() || e.is_request() || e.is_body())
}

fn categories<I, S>(parts: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        let p = p.as_ref().trim();
        if !p.is_empty() && !out.iter().any(|o| o == p) {
            out.push(p.to_string());
        }
    }
    (!out.is_empty()).then(|| out.join("; "))
}

fn html_to_md(html: Option<&str>) -> anyhow::Result<Option<String>> {
    match html.map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => {
            let h = markup::unwrap_escaped_html(h);
            let h = markup::drop_escaped_newlines(&h);
            Ok(Some(markup::employer_markdown(&htmd::convert(&h)?)))
        }
        None => Ok(None),
    }
}

fn remote_listed(board: &str, place: &str, description: &str, place_limits: bool) -> Eligibility {
    let raw = Some(place.to_string());
    if let Some(s) = eligibility_text::stated(description)
        && !s.only_cities
        && (!s.countries.is_empty() || !s.regions.is_empty())
    {
        let named = [s.regions, s.countries].concat().join("; ");
        return Eligibility {
            raw,
            evidence: Some(format!(
                "description: {}",
                s.evidence.join(" … ").chars().take(280).collect::<String>()
            )),
            ..eligibility_from_text(&named, Some(true))
        };
    }
    if eligibility_text::stated(description).is_some_and(|s| s.worldwide) {
        return Eligibility {
            raw,
            elsewhere: Elsewhere::Open,
            ..eligibility_from_text("", Some(true))
        };
    }
    let wider = eligibility_text::open_wider(description);
    if place_limits && !wider {
        return eligibility_from_text(place, Some(true));
    }
    let (elsewhere, evidence) = if wider {
        (
            Elsewhere::Open,
            format!("{board} lists a place; the posting suggests it is open more widely"),
        )
    } else {
        (
            Elsewhere::NotStated,
            format!("{board} lists a place, which may be the employer's, not a limit"),
        )
    };
    Eligibility {
        elsewhere,
        evidence: Some(evidence),
        ..eligibility_from_text(place, Some(true))
    }
}

fn alpha2(code: &str) -> Option<String> {
    let code = code.trim();
    (code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic()))
        .then(|| loker_core::country::to_alpha2(code).map(str::to_string))
        .flatten()
}

fn host_url(host: &str, path: &str) -> String {
    match std::env::var("LOKER_FETCH_BASE") {
        Ok(base) if !base.is_empty() => format!("{}/{host}{path}", base.trim_end_matches('/')),
        _ => format!("https://{host}{path}"),
    }
}

fn as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn as_f64(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod paced_tests {
    use super::*;
    use ephyra::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug, Clone, Copy)]
    enum Mode {
        Ok,
        Slow,
        Fail,
        Panic,
    }

    #[test]
    fn paced_covers_every_item_once_and_bounds_concurrency_under_failures_and_panics() {
        const HOSTS: &[&str] = &["h0", "h1", "h2", "h3", "h4"];
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        let make = |g: &mut ephyra::Source| {
            let cap = g.int(1..=10usize);
            let n = g.int(0..=30usize);
            let items: Vec<(&'static str, Mode)> = (0..n)
                .map(|_| {
                    let host = HOSTS[g.int(0..HOSTS.len())];
                    let mode = match g.int(0..4u8) {
                        0 => Mode::Ok,
                        1 => Mode::Slow,
                        2 => Mode::Fail,
                        _ => Mode::Panic,
                    };
                    (host, mode)
                })
                .collect();
            (cap, items)
        };
        check(&Config::default().tests(120), make, |(cap, items)| {
            rt.block_on(async {
                let active = Arc::new(AtomicUsize::new(0));
                let peak = Arc::new(AtomicUsize::new(0));
                let per_host: Arc<HashMap<&'static str, (AtomicUsize, AtomicUsize)>> = Arc::new(
                    HOSTS
                        .iter()
                        .map(|&h| (h, (AtomicUsize::new(0), AtomicUsize::new(0))))
                        .collect(),
                );
                let dispatched: Arc<std::sync::Mutex<HashMap<&'static str, Vec<usize>>>> =
                    Arc::new(std::sync::Mutex::new(HashMap::new()));
                let indexed: Vec<(usize, &'static str, Mode)> = items
                    .iter()
                    .enumerate()
                    .map(|(i, &(h, m))| (i, h, m))
                    .collect();
                let mut paced = Paced::start_with_gap(
                    indexed,
                    cap,
                    Duration::ZERO,
                    |(_, h, _)| *h,
                    |(idx, host, mode)| {
                        dispatched
                            .lock()
                            .unwrap()
                            .entry(host)
                            .or_default()
                            .push(idx);
                        let active = active.clone();
                        let peak = peak.clone();
                        let per_host = per_host.clone();
                        async move {
                            let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                            peak.fetch_max(cur, Ordering::SeqCst);
                            let (h_cur, h_peak) = &per_host[host];
                            let hc = h_cur.fetch_add(1, Ordering::SeqCst) + 1;
                            h_peak.fetch_max(hc, Ordering::SeqCst);
                            struct Guard {
                                active: Arc<AtomicUsize>,
                                per_host: Arc<HashMap<&'static str, (AtomicUsize, AtomicUsize)>>,
                                host: &'static str,
                            }
                            impl Drop for Guard {
                                fn drop(&mut self) {
                                    self.active.fetch_sub(1, Ordering::SeqCst);
                                    self.per_host[self.host].0.fetch_sub(1, Ordering::SeqCst);
                                }
                            }
                            let _guard = Guard {
                                active,
                                per_host,
                                host,
                            };
                            if matches!(mode, Mode::Slow) {
                                tokio::time::sleep(Duration::from_millis(2)).await;
                            }
                            match mode {
                                Mode::Ok | Mode::Slow => Ok(idx),
                                Mode::Fail => Err(Error::Invalid(format!("boom {idx}"))),
                                Mode::Panic => panic!("panic {idx}"),
                            }
                        }
                    },
                );
                let mut seen = vec![0usize; items.len()];
                while let Some((i, res)) = paced.next().await {
                    seen[i] += 1;
                    match (items[i].1, joined(res)) {
                        (Mode::Ok | Mode::Slow, Ok(got)) => assert_eq!(got, i),
                        (Mode::Fail | Mode::Panic, Err(_)) => {}
                        (mode, other) => panic!("unexpected result for {mode:?}: {other:?}"),
                    }
                }
                assert!(
                    seen.iter().all(|&c| c == 1),
                    "every item must be reported once: {seen:?}"
                );
                assert!(
                    peak.load(Ordering::SeqCst) <= cap,
                    "peak {} > cap {cap}",
                    peak.load(Ordering::SeqCst)
                );
                for (h, (cur, hp)) in per_host.iter() {
                    assert_eq!(cur.load(Ordering::SeqCst), 0, "leaked slot on {h}");
                    assert!(
                        hp.load(Ordering::SeqCst) <= FETCHES_PER_HOST,
                        "host {h} peak {} > {FETCHES_PER_HOST}",
                        hp.load(Ordering::SeqCst)
                    );
                }
                assert_eq!(active.load(Ordering::SeqCst), 0);
                let dispatched = dispatched.lock().unwrap();
                for &h in HOSTS {
                    let expected: Vec<usize> = items
                        .iter()
                        .enumerate()
                        .filter_map(|(i, (ih, _))| (*ih == h).then_some(i))
                        .collect();
                    let got = dispatched.get(h).cloned().unwrap_or_default();
                    assert_eq!(got, expected, "host {h} must dispatch in FIFO order");
                }
            });
        });
    }
}
