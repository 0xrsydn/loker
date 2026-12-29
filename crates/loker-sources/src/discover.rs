use std::collections::BTreeMap;
use std::path::Path;

use loker_core::api::{
    BoardTally, CONTRACT_VERSION, DiscoverParams, DiscoverReport, Error, Result, SearchTally,
};
use loker_core::board::{Ats, Board, BoardCheck, BoardStatus, Company, GreenhouseJob};
use loker_core::store::Store;
use serde_json::Value;

use crate::{
    HttpClient, Paced, Source, commoncrawl, get_json_unless_missing, get_text, joined, segment,
    url,
    websearch::{self, DEFAULT_QUERIES, Engine},
};

const ERRORS_SHOWN: usize = 10;
pub const RECHECK_AFTER: chrono::TimeDelta = chrono::TimeDelta::days(7);

pub struct Candidates {
    pub finder: String,
    pub boards: Vec<Board>,
    pub greenhouse_jobs: Vec<GreenhouseJob>,
    pub unreadable: u32,
}

const JOBS_TRIED_PER_HOST: usize = 2;

impl Candidates {
    pub fn collect(finder: String, found: impl IntoIterator<Item = Option<Board>>) -> Self {
        let mut by_key = BTreeMap::new();
        let mut unreadable = 0;
        for board in found {
            match board {
                Some(b) => {
                    by_key.entry(b.key()).or_insert(b);
                }
                None => unreadable += 1,
            }
        }
        Candidates {
            finder,
            boards: by_key.into_values().collect(),
            greenhouse_jobs: Vec::new(),
            unreadable,
        }
    }

    async fn resolve_greenhouse_jobs(&mut self, client: &HttpClient) -> Vec<String> {
        let mut by_host: BTreeMap<String, Vec<GreenhouseJob>> = BTreeMap::new();
        for job in std::mem::take(&mut self.greenhouse_jobs) {
            by_host.entry(job.host.clone()).or_default().push(job);
        }
        let hosts: Vec<Vec<GreenhouseJob>> = by_host.into_values().collect();
        let mut lookups = Paced::start(
            hosts.clone(),
            |_| Source::Greenhouse(String::new()).host().to_string(),
            |jobs| {
                let client = client.clone();
                async move { greenhouse_board_of(&client, &jobs).await }
            },
        );
        let mut found = Vec::new();
        let mut errors = Vec::new();
        while let Some((i, done)) = lookups.next().await {
            let jobs = &hosts[i];
            match done {
                Ok(Ok(Some(board))) => found.push(board),
                Ok(Ok(None)) => self.unreadable += jobs.len() as u32,
                Ok(Err(e)) => {
                    self.unreadable += jobs.len() as u32;
                    errors.push(format!("{}: {e}", jobs[0].host));
                }
                Err(e) => {
                    self.unreadable += jobs.len() as u32;
                    errors.push(format!("{}: task failed: {e}", jobs[0].host));
                }
            }
        }
        let mut by_key: BTreeMap<String, Board> = std::mem::take(&mut self.boards)
            .into_iter()
            .map(|b| (b.key(), b))
            .collect();
        for board in found {
            by_key.entry(board.key()).or_insert(board);
        }
        self.boards = by_key.into_values().collect();
        errors
    }
}

async fn greenhouse_board_of(
    client: &HttpClient,
    jobs: &[GreenhouseJob],
) -> anyhow::Result<Option<Board>> {
    let Some(first) = jobs.first() else {
        return Ok(None);
    };
    let guesses = first.slug_guesses();
    for id in jobs.iter().take(JOBS_TRIED_PER_HOST).map(|j| j.id) {
        for slug in &guesses {
            let api = url(
                "https://boards-api.greenhouse.io",
                &format!("/v1/boards/{}/jobs/{id}", segment(slug)),
            );
            if get_json_unless_missing(client, &api).await?.is_some() {
                return Ok(Board::new(Ats::Greenhouse, slug));
            }
        }
    }
    Ok(None)
}

pub fn read_lines(finder: String, text: &str) -> Candidates {
    let mut jobs = Vec::new();
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let boards: Vec<Option<Board>> = lines
        .filter_map(|l| {
            let board = Board::from_id(l).or_else(|| Board::from_url(l));
            match (board, GreenhouseJob::from_url(l)) {
                (None, Some(job)) => {
                    jobs.push(job);
                    None
                }
                (board, _) => Some(board),
            }
        })
        .collect();
    let mut candidates = Candidates::collect(finder, boards);
    candidates.greenhouse_jobs = jobs;
    candidates
}

pub async fn discover(
    store: &Store,
    client: &HttpClient,
    p: DiscoverParams,
) -> Result<DiscoverReport> {
    let only = |field: &str, set: bool, applies: &str| {
        if set {
            Err(Error::Invalid(format!(
                "`{field}` only applies to {applies}"
            )))
        } else {
            Ok(())
        }
    };
    let engine = Engine::parse(&p.from);
    if p.from != "commoncrawl" {
        only("crawl", p.crawl.is_some(), "commoncrawl")?;
    }
    if engine.is_none() {
        only("queries", !p.queries.is_empty(), "exa and parallel")?;
        if p.from != "commoncrawl" {
            only("again", p.again, "commoncrawl, exa and parallel")?;
        }
    }
    let mut cost_usd = None;
    let mut search = None;
    let mut ran = Vec::new();
    let mut errors = Vec::new();
    let (mut candidates, skipped) = match (p.from.as_str(), engine) {
        (_, Some(engine)) => {
            let mut asked = if p.queries.is_empty() {
                DEFAULT_QUERIES.map(String::from).to_vec()
            } else {
                p.queries.clone()
            };
            let mut seen = std::collections::HashSet::new();
            asked.retain(|q| seen.insert(engine.query_finder(q)));
            let total = asked.len();
            let mut queries = Vec::new();
            for q in asked {
                if p.again || !store.discovered(&engine.query_finder(&q)).await? {
                    queries.push(q);
                }
            }
            let skipped_queries = (total - queries.len()) as u32;
            if queries.is_empty() {
                search = Some(SearchTally {
                    run: 0,
                    skipped: skipped_queries,
                    excluded: 0,
                });
                (Candidates::collect(engine.name().to_string(), []), true)
            } else {
                let key = std::env::var(engine.key_var())
                    .ok()
                    .filter(|k| !k.is_empty())
                    .ok_or_else(|| Error::Invalid(format!("{} is not set", engine.key_var())))?;
                let finders = Engine::ALL.map(Engine::name);
                let known = store
                    .search_exclusions(&finders, engine.exclude_cap())
                    .await?;
                let searched = websearch::candidates(client, engine, &key, &queries, known)
                    .await
                    .map_err(Error::Internal)?;
                search = Some(SearchTally {
                    run: searched.ran.len() as u32,
                    skipped: skipped_queries,
                    excluded: searched.excluded,
                });
                ran = searched
                    .ran
                    .into_iter()
                    .map(|(q, n)| (engine.query_finder(&q), n))
                    .collect();
                cost_usd = searched.cost_usd;
                errors = searched.errors;
                (searched.candidates, false)
            }
        }
        ("commoncrawl", None) => {
            let crawl = match p.crawl {
                Some(c) if commoncrawl::valid_crawl(&c) => c,
                Some(c) => {
                    return Err(Error::Invalid(format!(
                        "`{c}` is not a crawl id (like CC-MAIN-2026-43)"
                    )));
                }
                None => commoncrawl::latest_crawl(client)
                    .await
                    .map_err(Error::Internal)?,
            };
            let finder = format!("commoncrawl:{crawl}");
            if !p.again && store.discovered(&finder).await? {
                (Candidates::collect(finder, []), true)
            } else {
                let found = commoncrawl::candidates(client, &crawl)
                    .await
                    .map_err(Error::Internal)?;
                (found, false)
            }
        }
        (path, None) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| Error::Invalid(format!("reading {path}: {e}")))?;
            let name = Path::new(path)
                .file_name()
                .map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
            (read_lines(format!("file:{name}"), &text), false)
        }
    };
    if !skipped {
        errors.extend(candidates.resolve_greenhouse_jobs(client).await);
    }
    let new = if skipped {
        0
    } else {
        let new = store
            .add_boards(&candidates.finder, &candidates.boards)
            .await?;
        store
            .finish_discovery(&candidates.finder, candidates.boards.len() as u32)
            .await?;
        for (finder, found) in &ran {
            store.finish_discovery(finder, *found).await?;
        }
        new
    };
    let (checked, check_errors) = check_due(store, client, p.check).await?;
    errors.extend(check_errors);
    errors.truncate(ERRORS_SHOWN);
    Ok(DiscoverReport {
        contract_version: CONTRACT_VERSION,
        finder: candidates.finder,
        skipped,
        found: candidates.boards.len() as u32,
        new,
        unreadable: candidates.unreadable,
        cost_usd,
        search,
        checked,
        boards: tally(store).await?,
        errors,
    })
}

async fn check_due(
    store: &Store,
    client: &HttpClient,
    limit: Option<u32>,
) -> Result<(BoardTally, Vec<String>)> {
    let boards = store
        .boards_due(chrono::Utc::now() - RECHECK_AFTER, limit)
        .await?;
    let mut checked = BoardTally::default();
    let mut errors = Vec::new();
    let mut checks = Paced::start(
        boards.clone(),
        |b| Source::from(b).host().to_string(),
        |b| {
            let client = client.clone();
            async move { check_board(&client, &b).await.map_err(Error::Internal) }
        },
    );
    while let Some((i, done)) = checks.next().await {
        let board = &boards[i];
        match joined(done) {
            Ok(check) => {
                store.record_board_check(board, Ok(&check)).await?;
                checked.add(check.status, 1);
            }
            Err(e) => {
                let message = e.to_string();
                store.record_board_check(board, Err(&message)).await?;
                checked.failed += 1;
                if errors.len() < ERRORS_SHOWN {
                    errors.push(format!("{board}: {message}"));
                }
            }
        }
    }
    Ok((checked, errors))
}

async fn tally(store: &Store) -> Result<BoardTally> {
    let mut boards = BoardTally::default();
    for (status, failed, n) in store.board_counts().await? {
        boards.add(status, n);
        if failed && status == BoardStatus::Unchecked {
            boards.failed += n;
        }
    }
    Ok(boards)
}

pub async fn check_board(client: &HttpClient, board: &Board) -> anyhow::Result<BoardCheck> {
    let slug = segment(&board.slug);
    let missing = BoardCheck {
        slug: board.slug.clone(),
        status: BoardStatus::Missing,
        jobs: None,
        company: None,
    };
    match board.ats {
        Ats::Ashby => {
            let api = url(
                "https://api.ashbyhq.com",
                &format!("/posting-api/job-board/{slug}"),
            );
            let Some(body) = get_json_unless_missing(client, &api).await? else {
                return Ok(missing);
            };
            let jobs: Vec<&Value> = body
                .get("jobs")
                .and_then(Value::as_array)
                .map(|all| {
                    all.iter()
                        .filter(|j| j.get("isListed").and_then(Value::as_bool) != Some(false))
                        .collect()
                })
                .unwrap_or_default();
            let spelled = jobs
                .iter()
                .filter_map(|j| j.get("jobUrl")?.as_str())
                .filter_map(Board::from_url)
                .find(|b| b.key() == board.key())
                .map_or_else(|| board.slug.clone(), |b| b.slug);
            let company = if jobs.is_empty() {
                None
            } else {
                let page = url(
                    "https://jobs.ashbyhq.com",
                    &format!("/{}", segment(&spelled)),
                );
                page_company(client, &page, ashby_organization).await
            };
            Ok(BoardCheck::answered(
                spelled,
                !jobs.is_empty(),
                Some(jobs.len() as u32),
                company,
            ))
        }
        Ats::Breezy => {
            let spelled = board.slug.to_lowercase();
            let host = format!("{spelled}.breezy.hr");
            let api = crate::host_url(&host, "/json");
            let Some(body) = get_json_unless_missing(client, &api).await? else {
                return Ok(missing);
            };
            let jobs = body.as_array().map(Vec::as_slice).unwrap_or_default();
            let company = jobs
                .iter()
                .find_map(|j| j.pointer("/company/name")?.as_str())
                .and_then(|name| Company::new(name, None));
            Ok(BoardCheck::answered(
                spelled,
                !jobs.is_empty(),
                Some(jobs.len() as u32),
                company,
            ))
        }
        Ats::Greenhouse => {
            let api = url(
                "https://boards-api.greenhouse.io",
                &format!("/v1/boards/{slug}/jobs"),
            );
            let Some(body) = get_json_unless_missing(client, &api).await? else {
                return Ok(missing);
            };
            let jobs = body
                .get("jobs")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let company = jobs
                .iter()
                .find_map(|j| j.get("company_name")?.as_str())
                .and_then(|name| Company::new(name, None));
            Ok(BoardCheck::answered(
                board.slug.to_lowercase(),
                !jobs.is_empty(),
                Some(jobs.len() as u32),
                company,
            ))
        }
        Ats::Lever => {
            let api = url(
                "https://api.lever.co",
                &format!("/v0/postings/{slug}?mode=json&limit=1"),
            );
            let Some(body) = get_json_unless_missing(client, &api).await? else {
                return Ok(missing);
            };
            let live = body.as_array().is_some_and(|a| !a.is_empty());
            let company = if live {
                let page = url("https://jobs.lever.co", &format!("/{slug}"));
                page_company(client, &page, page_title).await
            } else {
                None
            };
            Ok(BoardCheck::answered(
                board.slug.clone(),
                live,
                None,
                company,
            ))
        }
        Ats::Recruitee => {
            let host = format!("{}.recruitee.com", board.slug.to_lowercase());
            let api = crate::host_url(&host, "/api/offers/");
            let Some(body) = get_json_unless_missing(client, &api).await? else {
                return Ok(missing);
            };
            let offers = body
                .get("offers")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let company = offers
                .iter()
                .find_map(|o| o.get("company_name")?.as_str())
                .and_then(|name| Company::new(name, None));
            Ok(BoardCheck::answered(
                board.slug.to_lowercase(),
                !offers.is_empty(),
                Some(offers.len() as u32),
                company,
            ))
        }
        Ats::SmartRecruiters => {
            let api = url(
                "https://api.smartrecruiters.com",
                &format!("/v1/companies/{slug}/postings?limit=1"),
            );
            let Some(body) = get_json_unless_missing(client, &api).await? else {
                return Ok(missing);
            };
            let total = body.get("totalFound").and_then(Value::as_u64).unwrap_or(0);
            let first = body.pointer("/content/0/company");
            let spelled = first
                .and_then(|c| c.get("identifier")?.as_str())
                .filter(|id| id.eq_ignore_ascii_case(&board.slug))
                .map_or_else(|| board.slug.clone(), String::from);
            let company = first
                .and_then(|c| c.get("name")?.as_str())
                .and_then(|name| Company::new(name, None));
            Ok(BoardCheck::answered(
                spelled,
                total > 0,
                Some(total as u32),
                company,
            ))
        }
        Ats::Workable => {
            let spelled = board.slug.to_lowercase();
            let api = url(
                "https://apply.workable.com",
                &format!("/api/v1/widget/accounts/{}", segment(&spelled)),
            );
            let Some(body) = get_json_unless_missing(client, &api).await? else {
                return Ok(missing);
            };
            let jobs = body
                .get("jobs")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let company = body
                .get("name")
                .and_then(Value::as_str)
                .and_then(|name| Company::new(name, None));
            Ok(BoardCheck::answered(
                spelled,
                !jobs.is_empty(),
                Some(jobs.len() as u32),
                company,
            ))
        }
    }
}

async fn page_company(
    client: &HttpClient,
    page: &str,
    read: fn(&str) -> Option<Company>,
) -> Option<Company> {
    match get_text(client, page).await {
        Ok(html) => read(&html),
        Err(e) => {
            tracing::warn!(%page, "no company name from the board page: {e}");
            None
        }
    }
}

pub fn ashby_organization(html: &str) -> Option<Company> {
    let marker = "window.__appData = ";
    let data = &html[html.find(marker)? + marker.len()..];
    let app: Value = serde_json::Deserializer::from_str(data)
        .into_iter()
        .next()?
        .ok()?;
    let org = app.get("organization")?;
    Company::new(
        org.get("name")?.as_str()?,
        org.get("publicWebsite").and_then(Value::as_str),
    )
}

pub fn page_title(html: &str) -> Option<Company> {
    let start = html.find("<title>")? + "<title>".len();
    let end = start + html[start..].find("</title>")?;
    Company::new(&html[start..end], None)
}
