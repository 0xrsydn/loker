use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use loker::App;
use loker_core::api::{
    BoardTally, CheckStatus, DiscoverParams, DiscoverReport, DoctorReport, GetJobsParams,
    GetJobsResult, Hit, IngestAllReport, IngestParams, MinVerdict, RoleEnrichReport, SearchHit,
    SearchParams, SearchResult, Sort, SourcesEval, VerifyParams, VerifyReport, View,
};
use loker_core::home::loker_home;
use loker_core::model::Seniority;
use loker_core::role::{Modifier, Role};
use serde::Serialize;

#[derive(Parser)]
#[command(
    name = "loker",
    version,
    about = "Self-hosted job aggregator: eligibility-aware search for humans and agents",
    after_help = "`loker help <command>` shows a command's options; `loker skill show` explains how the commands fit together."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Fetch a source once and store what it returns (or every configured source with --all).
    Ingest {
        /// Source: himalayas, jobicy, remoteok, weworkremotely, lokerid, dealls, glints, workable, ycombinator, greenhouse:<board>, ashby:<board>, breezy:<board>, lever:<site>, recruitee:<board>, smartrecruiters:<company>, workable:<account>, jsonld:<url>.
        #[arg(required_unless_present = "all")]
        source: Option<String>,
        /// Every enabled source in config.toml; exits non-zero if any fails.
        #[arg(long, conflicts_with_all = ["source", "pages", "country", "company", "remote"])]
        all: bool,
        /// Pages to fetch, default 3, at most 50 (himalayas, workable: 20 jobs each; lokerid: 21 jobs each, at most 20 pages; dealls: 55 jobs each; glints: 100 jobs per sitemap file plus a 15-bucket recent-search pass; ycombinator: 40 companies each).
        #[arg(long)]
        pages: Option<u32>,
        /// Only fetch jobs the source says are open to this country (ISO code; himalayas, workable).
        #[arg(long)]
        country: Option<String>,
        /// Company display name for an employer board (Ashby and Lever only give the slug).
        #[arg(long)]
        company: Option<String>,
        /// Every job on this employer board is remote; its locations are where you can be based.
        #[arg(long)]
        remote: bool,
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Search stored jobs: every word first, then partial matches.
    Search {
        /// Words to look for; with none, every job the filters keep.
        query: Vec<String>,
        /// Only jobs open to someone based in this country (ISO code or name).
        #[arg(long)]
        country: Option<String>,
        /// Accept on-site or hybrid jobs in these cities (needs --country), e.g. "Jakarta Selatan".
        #[arg(long, value_delimiter = ',')]
        accept_onsite: Vec<String>,
        /// Your UTC offset in hours, e.g. 7 or -5 or 5.5.
        #[arg(long, allow_hyphen_values = true)]
        tz: Option<f64>,
        /// Maximum results, default 20, from 1 to 100.
        #[arg(long)]
        limit: Option<u32>,
        /// Skip this many results (the previous page's "next offset").
        #[arg(long)]
        offset: Option<u32>,
        /// Rank by score alone instead of putting jobs with every word first.
        #[arg(long)]
        any_word: bool,
        /// `newest` orders by posting date instead of by how well jobs match.
        #[arg(long, value_parser = ["relevance", "newest"], default_value = "relevance")]
        sort: String,
        /// Keep only jobs whose verdict is at least this good (needs --country).
        #[arg(long, value_parser = ["yes", "maybe"])]
        min_verdict: Option<String>,
        /// Keep only jobs in these roles or with these modifiers, at any level
        /// (`engineering`, `backend`, `forward_deployed`); see `loker roles`.
        #[arg(long, value_delimiter = ',')]
        role: Vec<String>,
        /// Keep only jobs at these levels; jobs that state none are dropped.
        #[arg(long, value_delimiter = ',', value_parser = ["intern", "junior", "mid", "senior", "lead", "executive"])]
        seniority: Vec<String>,
        /// Your years of experience: drops jobs that require more; jobs that
        /// state none are kept.
        #[arg(long)]
        years: Option<u8>,
        /// Keep only jobs posted in the last this many days; undated jobs are dropped.
        #[arg(long, value_name = "DAYS")]
        posted_within: Option<u32>,
        /// Return only id, title, company, link, scope, level, pay, years, date and verdict.
        #[arg(long)]
        compact: bool,
        /// Return only id, title, company, level and verdict.
        #[arg(long, conflicts_with = "compact")]
        titles: bool,
        /// Print the contract JSON (identical to MCP structured content).
        #[arg(long)]
        json: bool,
    },
    /// Show full details for job ids from a search.
    Get {
        /// Job ids (`j_...`) as a search prints them, at most 100.
        ids: Vec<String>,
        /// Include the verdict for someone based in this country.
        #[arg(long)]
        country: Option<String>,
        /// Accept on-site or hybrid jobs in these cities (needs --country), e.g. "Jakarta Selatan".
        #[arg(long, value_delimiter = ',')]
        accept_onsite: Vec<String>,
        /// Your UTC offset in hours.
        #[arg(long, allow_hyphen_values = true)]
        tz: Option<f64>,
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Manage $LOKER_HOME/config.toml.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Inspect sources.
    Sources {
        #[command(subcommand)]
        command: SourcesCommand,
    },
    /// Show what is stored.
    Stats {
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// The role vocabulary: families, roles and modifiers for --role.
    Roles {
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        command: Option<RolesCommand>,
    },
    /// Find company boards (Ashby, Breezy, Greenhouse, Lever, Recruitee, SmartRecruiters, Workable), then ask each new one's ATS whether it exists and has jobs.
    Discover {
        /// `commoncrawl` (Common Crawl's URL index), `exa` or `parallel` (web search; needs EXA_API_KEY or PARALLEL_API_KEY), or a file of board URLs or ids (`ashby:<slug>`), one per line.
        #[arg(long, default_value = "commoncrawl")]
        from: String,
        /// Common Crawl crawl id, e.g. CC-MAIN-2026-43 (default: the newest).
        #[arg(long)]
        crawl: Option<String>,
        /// Read a crawl, or send a search query, again although an earlier run did.
        #[arg(long)]
        again: bool,
        /// With exa or parallel: a search, repeatable; up to 100 results each, shared between the ATSs (one search per ATS), under $0.20; describe the companies wanted, not keywords (default: a dozen roles and sectors).
        #[arg(long = "query")]
        queries: Vec<String>,
        /// Check at most this many unchecked boards (default: all; 0 checks none).
        #[arg(long)]
        check: Option<u32>,
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Fetch sources live (storing nothing) and check adapter invariants.
    /// Exits non-zero if any source fails.
    Verify {
        /// Sources to check (default: the enabled sources in config.toml, or every source in the store without one).
        sources: Vec<String>,
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Check the setup: home, config, database, each source's last fetch,
    /// optional provider keys. Exits non-zero if a check fails.
    Doctor {
        /// Also fetch every enabled source live (as `verify`).
        #[arg(long)]
        live: bool,
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Print the v1 contract's JSON Schemas, or write them to a directory.
    Schema {
        /// Write one file per schema into this directory instead of printing them.
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// Serve the MCP tools over stdio (for Claude Code, Cursor, etc.).
    Mcp,
    /// The agent skill: what loker is and how its commands fit together.
    Skill {
        #[command(subcommand)]
        command: SkillCommand,
    },
}

#[derive(Subcommand)]
enum SkillCommand {
    /// Print the skill (a SKILL.md) for an agent to read or save.
    Show,
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Write a starting config.toml (refuses to overwrite one).
    Init {
        /// Where you are (ISO code): turns on Himalayas' and Workable's search for it, plus local sources where available (ID: Loker.id, Dealls, Glints).
        #[arg(long)]
        country: Option<String>,
    },
    /// Parse config.toml and list the sources it enables.
    Check,
}

#[derive(Subcommand)]
enum RolesCommand {
    /// Classify roles with [providers.local] and the OpenRouter Decisions model
    /// in [providers.decisions] or --model (needs OPENROUTER_API_KEY): jobs with
    /// no cached answer from that model. With both, the remote model is asked
    /// only where the local model is unsure.
    Enrich {
        /// Ask about at most this many jobs.
        #[arg(long)]
        limit: Option<usize>,
        /// Override the OpenRouter Decisions model for this run (e.g. cloudflare/clef, typesafe/jev-1.14-20261014).
        #[arg(long)]
        model: Option<String>,
        /// Ask the remote Decisions model for every active job, ignoring local confidence thresholds.
        #[arg(long, alias = "all-jev")]
        all_remote: bool,
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum SourcesCommand {
    /// Per-source coverage, overlap, blocked merges and eligibility conflicts.
    Eval {
        /// Print the contract JSON instead of text.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug)]
struct StdoutClosed;

impl std::fmt::Display for StdoutClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stdout closed")
    }
}

impl std::error::Error for StdoutClosed {}

fn finish_write(res: io::Result<()>) -> anyhow::Result<()> {
    match res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Err(StdoutClosed.into()),
        Err(e) => Err(e.into()),
    }
}

fn write_stderr_line(msg: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "{msg}");
}

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    // Logs go to stderr: stdout carries results, and for `mcp`, the protocol.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => match e.print() {
            Ok(()) => return Ok(ExitCode::from(e.exit_code() as u8)),
            Err(io_err) if io_err.kind() == io::ErrorKind::BrokenPipe => {
                return Ok(ExitCode::SUCCESS);
            }
            Err(io_err) => return Err(io_err.into()),
        },
    };
    let mut out = BufWriter::new(io::stdout());
    let outcome = run(cli, &mut out).await;
    let flush = finish_write(out.flush());
    match (outcome, flush) {
        (Ok(code), Ok(())) => Ok(code),
        (Err(e), _) if e.is::<StdoutClosed>() => Ok(ExitCode::SUCCESS),
        (_, Err(e)) if e.is::<StdoutClosed>() => Ok(ExitCode::SUCCESS),
        (Err(e), _) => Err(e),
        (Ok(_), Err(e)) => Err(e),
    }
}

async fn run(cli: Cli, out: &mut impl Write) -> anyhow::Result<ExitCode> {
    if let Command::Schema { out: dir } = &cli.command {
        write_schemas(dir.as_deref(), out)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Skill {
        command: SkillCommand::Show,
    } = &cli.command
    {
        finish_write(out.write_all(include_str!("../skill/SKILL.md").as_bytes()))?;
        return Ok(ExitCode::SUCCESS);
    }
    let app = App::open(&loker_home()?).await?;

    match cli.command {
        Command::Ingest {
            all: true, json, ..
        } => {
            let report = app.ingest_all().await?;
            if let Some(n) = &report.notice {
                write_stderr_line(n);
            }
            if json {
                print_json(out, &report)?;
            } else {
                finish_write(print_ingest_all(out, &report))?;
            }
            if !report.ok {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Ingest {
            source,
            pages,
            country,
            company,
            remote,
            json,
            ..
        } => {
            let source = source.expect("clap requires a source without --all");
            let s = app
                .ingest(IngestParams {
                    source: source.clone(),
                    pages,
                    country,
                    company,
                    remote: remote.then_some(true),
                })
                .await?;
            if json {
                print_json(out, &s)?;
            } else {
                finish_write(writeln!(out, "{source}: {}", ingest_line(&s)))?;
            }
        }
        Command::Config {
            command: ConfigCommand::Init { country },
        } => {
            let path = loker_core::config::init(app.home(), country.as_deref())?;
            finish_write(writeln!(out, "wrote {}", path.display()))?;
            finish_write(writeln!(out, "next: loker ingest --all, then loker doctor"))?;
        }
        Command::Config {
            command: ConfigCommand::Check,
        } => {
            let path = loker_core::config::path(app.home());
            let sources = app
                .config_check()?
                .ok_or_else(|| anyhow::anyhow!("no {} (`loker config init`)", path.display()))?;
            let mut bad = 0;
            for s in &sources {
                let state = if s.enabled { "enabled " } else { "disabled" };
                match &s.error {
                    None => finish_write(writeln!(out, "{state} {}", s.id))?,
                    Some(e) => {
                        bad += 1;
                        finish_write(writeln!(out, "INVALID  {}: {e}", s.id))?;
                    }
                }
            }
            if bad > 0 {
                anyhow::bail!("{bad} invalid source(s) in {}", path.display());
            }
            finish_write(writeln!(out, "{} ok", path.display()))?;
        }
        Command::Search {
            query,
            country,
            accept_onsite,
            tz,
            limit,
            offset,
            min_verdict,
            role,
            seniority,
            years,
            posted_within,
            compact,
            titles,
            any_word,
            sort,
            json,
        } => {
            let q = query.join(" ");
            let result = app
                .search_jobs(SearchParams {
                    q,
                    country,
                    accept_onsite_in: accept_onsite,
                    tz,
                    limit,
                    offset,
                    min_verdict: min_verdict.map(|v| match v.as_str() {
                        "yes" => MinVerdict::Yes,
                        _ => MinVerdict::Maybe,
                    }),
                    role: role
                        .iter()
                        .map(|r| {
                            serde_json::from_value(serde_json::Value::String(r.clone())).map_err(
                                |_| anyhow::anyhow!("unknown role `{r}` (see `loker roles`)"),
                            )
                        })
                        .collect::<anyhow::Result<_>>()?,
                    seniority: seniority
                        .iter()
                        .map(|s| serde_json::from_value(serde_json::Value::String(s.clone())))
                        .collect::<Result<_, _>>()?,
                    experience_years: years,
                    posted_within_days: posted_within,
                    view: if titles {
                        View::Titles
                    } else if compact {
                        View::Compact
                    } else {
                        View::Full
                    },
                    any_word,
                    sort: if sort == "newest" {
                        Sort::Newest
                    } else {
                        Sort::Relevance
                    },
                })
                .await?;
            if json {
                print_json(out, &result)?;
            } else {
                finish_write(print_search(out, &result))?;
            }
        }
        Command::Get {
            ids,
            country,
            accept_onsite,
            tz,
            json,
        } => {
            let result = app
                .get_jobs(GetJobsParams {
                    ids,
                    country,
                    accept_onsite_in: accept_onsite,
                    tz,
                })
                .await?;
            if json {
                print_json(out, &result)?;
            } else {
                finish_write(print_get(out, &result))?;
            }
        }
        Command::Roles {
            command:
                Some(RolesCommand::Enrich {
                    limit,
                    model,
                    all_remote,
                    json,
                }),
            ..
        } => {
            let report = app.enrich_roles(limit, model, all_remote).await?;
            if json {
                print_json(out, &report)?;
            } else {
                finish_write(print_enrich(out, &report))?;
            }
            if report.failed > 0 {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Roles { json, .. } => {
            let roles = app.list_roles();
            if json {
                print_json(out, &roles)?;
            } else {
                for r in &roles.roles {
                    let id = id_str(r.id);
                    let indent = if r.family.is_some() { "  " } else { "" };
                    finish_write(writeln!(out, "{indent}{id:<24} {}", r.definition))?;
                }
                finish_write(writeln!(out))?;
                for m in &roles.modifiers {
                    finish_write(writeln!(
                        out,
                        "{:<24} {} (modifier)",
                        id_str(m.id),
                        m.definition
                    ))?;
                }
            }
        }
        Command::Stats { json } => {
            let stats = app.stats().await?;
            if json {
                print_json(out, &stats)?;
            } else {
                for s in &stats.by_scope {
                    finish_write(writeln!(out, "{:>10}  {}", s.scope, s.count))?;
                }
                finish_write(writeln!(out, "{:>10}  {}", "total", stats.total))?;
            }
        }
        Command::Sources {
            command: SourcesCommand::Eval { json },
        } => {
            let eval = app.sources_eval().await?;
            if json {
                print_json(out, &eval)?;
            } else {
                finish_write(print_eval(out, &eval))?;
            }
        }
        Command::Discover {
            from,
            crawl,
            again,
            queries,
            check,
            json,
        } => {
            let report = app
                .discover(DiscoverParams {
                    from,
                    crawl,
                    again,
                    queries,
                    check,
                })
                .await?;
            if json {
                print_json(out, &report)?;
            } else {
                finish_write(print_discover(out, &report))?;
            }
        }
        Command::Verify { sources, json } => {
            let report = app.verify(VerifyParams { sources }).await?;
            if json {
                print_json(out, &report)?;
            } else {
                finish_write(print_verify(out, &report))?;
            }
            if !report.ok {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Doctor { live, json } => {
            let report = app.doctor(live).await?;
            if json {
                print_json(out, &report)?;
            } else {
                finish_write(print_doctor(out, &report))?;
            }
            if !report.ok {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Schema { .. } | Command::Skill { .. } => {
            unreachable!("handled before opening the store")
        }
        Command::Mcp => loker::mcp::serve_stdio(Arc::new(app)).await?,
    }
    Ok(ExitCode::SUCCESS)
}

fn print_enrich(out: &mut impl Write, r: &RoleEnrichReport) -> io::Result<()> {
    let mut local = Vec::new();
    if r.local_answered > 0 {
        local.push(format!("local model answered {}", r.local_answered));
    }
    if r.local_kept > 0 {
        local.push(format!("kept {} local answer(s)", r.local_kept));
    }
    let local = if local.is_empty() {
        String::new()
    } else {
        format!(" ({})", local.join(", "))
    };
    writeln!(
        out,
        "{}: asked {}, answered {}, failed {}, ${:.4}{local}; {} job(s) changed role",
        r.model, r.asked, r.answered, r.failed, r.cost_usd, r.reclassified
    )?;
    for e in &r.errors {
        write_stderr_line(format!("  {e}"));
    }
    Ok(())
}

fn print_json(out: &mut impl Write, v: &impl Serialize) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(v)?;
    finish_write(writeln!(out, "{text}"))
}

fn print_search(out: &mut impl Write, r: &SearchResult) -> io::Result<()> {
    if let Some(n) = &r.notice {
        writeln!(out, "{n}")?;
    }
    for hit in &r.jobs {
        match hit {
            Hit::Full(hit) => print_hit(out, hit)?,
            Hit::Compact(c) => {
                let elig = match &c.eligible {
                    Some(v) => format!("{}: {}", format!("{:?}", v.kind).to_lowercase(), v.reason),
                    None => format!("{:?}", c.scope).to_lowercase(),
                };
                let pay = c.pay.as_deref().unwrap_or("pay n/a");
                let yrs = years_text(c.min_years);
                writeln!(
                    out,
                    "{}  {} — {}{}{}\n    {elig} · {pay}{yrs}\n    {}",
                    c.id,
                    c.title,
                    c.company,
                    about(c.seniority, &c.roles, &c.modifiers),
                    partial_mark(c.partial),
                    c.url
                )?;
            }
            Hit::Titles(t) => {
                let verdict = t
                    .verdict
                    .map(|v| format!(" · {}", format!("{v:?}").to_lowercase()))
                    .unwrap_or_default();
                writeln!(
                    out,
                    "{}  {} — {}{}{verdict}{}",
                    t.id,
                    t.title,
                    t.company,
                    about(t.seniority, &t.roles, &t.modifiers),
                    partial_mark(t.partial)
                )?;
            }
        }
    }
    let verdicts = r
        .verdicts
        .map(|v| format!(" ({} yes, {} maybe, {} unknown)", v.yes, v.maybe, v.unknown))
        .unwrap_or_default();
    match r.next_offset {
        Some(n) => write_stderr_line(format!(
            "{} of {} result(s), {} with every word{verdicts}; more with --offset {n}",
            r.count, r.total, r.full_matches
        )),
        None => write_stderr_line(format!(
            "{} of {} result(s), {} with every word{verdicts}",
            r.count, r.total, r.full_matches
        )),
    }
    Ok(())
}

fn print_hit(out: &mut impl Write, hit: &SearchHit) -> io::Result<()> {
    let job = &hit.job;
    let pay = job
        .pay
        .as_ref()
        .map(|p| p.raw.as_str())
        .unwrap_or("pay n/a");
    let elig = match &hit.eligible {
        Some(v) => format!("{}: {}", format!("{:?}", v.kind).to_lowercase(), v.reason),
        None => format!("{:?}", job.eligibility.scope()).to_lowercase(),
    };
    let yrs = years_text(job.experience.as_ref().map(|e| e.min_years));
    let via: Vec<&str> = job.sources.iter().map(|s| s.source.as_str()).collect();
    let roles: Vec<Role> = job
        .role
        .iter()
        .flat_map(|r| std::iter::once(r.primary).chain(r.secondary.iter().copied()))
        .collect();
    let modifiers = job
        .role
        .as_ref()
        .map(|r| r.modifiers.as_slice())
        .unwrap_or(&[]);
    writeln!(
        out,
        "{}  {} — {}{}{}\n    {elig} · {pay}{yrs}\n    {}  (via {})",
        job.id,
        job.title,
        job.company,
        about(job.seniority, &roles, modifiers),
        partial_mark(hit.partial),
        job.url,
        via.join(", ")
    )
}

fn id_str(v: impl Serialize) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn roles_text(roles: &[Role], modifiers: &[Modifier]) -> String {
    let ids: Vec<String> = roles
        .iter()
        .map(id_str)
        .chain(modifiers.iter().map(id_str))
        .collect();
    if ids.is_empty() {
        String::new()
    } else {
        format!(" [{}]", ids.join(", "))
    }
}

fn about(s: Option<Seniority>, roles: &[Role], modifiers: &[Modifier]) -> String {
    format!("{}{}", level(s), roles_text(roles, modifiers))
}

fn level(s: Option<Seniority>) -> String {
    s.map(|s| {
        format!(
            " · {}",
            serde_json::to_value(s).unwrap().as_str().unwrap_or("")
        )
    })
    .unwrap_or_default()
}

fn years_text(min: Option<u8>) -> String {
    match min {
        Some(0) => " · no experience needed".into(),
        Some(n) => format!(" · {n}+ yrs"),
        None => String::new(),
    }
}

fn partial_mark(partial: bool) -> &'static str {
    if partial { "  (partial match)" } else { "" }
}

fn print_get(out: &mut impl Write, r: &GetJobsResult) -> io::Result<()> {
    for hit in &r.jobs {
        print_hit(out, hit)?;
        if hit.job.status != "active" {
            writeln!(out, "    status: {}", hit.job.status)?;
        }
    }
    for id in &r.missing {
        write_stderr_line(format!("{id}: no such job"));
    }
    Ok(())
}

fn print_eval(out: &mut impl Write, e: &SourcesEval) -> io::Result<()> {
    writeln!(
        out,
        "{} active jobs from {} live listings ({:.2} listings per job), {} closed jobs, {} blocked merges\n",
        e.canonical_jobs, e.source_jobs, e.listings_per_job, e.closed_jobs, e.blocked_keys
    )?;
    writeln!(
        out,
        "{:<22} {:>5} {:>5} {:>6}  {:>5} {:>5} {:>5} {:>7} {:>6} {:>5}  {:>8}  last run",
        "source",
        "live",
        "gone",
        "unique",
        "scope",
        "tz",
        "pay",
        "pay_usd",
        "posted",
        "desc",
        "unmapped"
    )?;
    let pct = |v: f64| format!("{:.0}%", v * 100.0);
    for s in &e.sources {
        let c = &s.coverage;
        let run = s
            .last_run
            .as_ref()
            .map(|r| match &r.error {
                Some(err) => format!("{} FAILED: {err}", r.status),
                None => format!(
                    "{} new, {} merged, {} closed, {} held, {} skipped",
                    r.new.unwrap_or(0),
                    r.merged.unwrap_or(0),
                    r.closed.unwrap_or(0),
                    r.held.unwrap_or(0),
                    r.skipped.unwrap_or(0)
                ),
            })
            .unwrap_or_default();
        writeln!(
            out,
            "{:<22} {:>5} {:>5} {:>6}  {:>5} {:>5} {:>5} {:>7} {:>6} {:>5}  {:>8}  {run}",
            s.source,
            s.jobs,
            s.gone,
            s.unique,
            pct(c.scope),
            pct(c.timezone),
            pct(c.pay),
            pct(c.pay_usd),
            pct(c.posted_at),
            pct(c.description),
            s.location_unmapped
        )?;
    }
    if !e.overlaps.is_empty() {
        writeln!(out, "\noverlaps")?;
        for o in &e.overlaps {
            writeln!(out, "  {:<22} ∩ {:<22} {}", o.a, o.b, o.shared)?;
        }
    }
    if !e.scope_conflicts.is_empty() {
        writeln!(out, "\neligibility conflicts ({})", e.scope_conflicts.len())?;
        for c in e.scope_conflicts.iter().take(10) {
            writeln!(out, "  {}  {}\n      {}", c.job_id, c.job, c.scopes)?;
        }
    }
    Ok(())
}

fn print_discover(out: &mut impl Write, r: &DiscoverReport) -> io::Result<()> {
    let tally = |t: &BoardTally| {
        format!(
            "{} live, {} empty, {} missing, {} private, {} unchecked, {} failed",
            t.live, t.empty, t.missing, t.private, t.unchecked, t.failed
        )
    };
    if r.skipped {
        writeln!(out, "{}: read before (--again reads it anew)", r.finder)?;
    } else {
        writeln!(
            out,
            "{}: {} boards, {} new, {} unreadable",
            r.finder, r.found, r.new, r.unreadable
        )?;
    }
    if let Some(s) = &r.search {
        writeln!(
            out,
            "searches: {} sent, {} sent before (--again sends them), {} known boards left out",
            s.run, s.skipped, s.excluded
        )?;
    }
    if let Some(cost) = r.cost_usd {
        writeln!(out, "search cost: ${cost:.3}")?;
    }
    writeln!(out, "checked: {}", tally(&r.checked))?;
    writeln!(out, "boards:  {}", tally(&r.boards))?;
    for e in &r.errors {
        writeln!(out, "    {e}")?;
    }
    Ok(())
}

fn print_verify(out: &mut impl Write, r: &VerifyReport) -> io::Result<()> {
    let mark = |s: CheckStatus| match s {
        CheckStatus::Pass => "pass",
        CheckStatus::Warn => "WARN",
        CheckStatus::Fail => "FAIL",
    };
    for src in &r.sources {
        writeln!(
            out,
            "{} {}  ({} items)",
            mark(src.status),
            src.source,
            src.fetched
        )?;
        for c in &src.checks {
            writeln!(out, "    {:<4} {:<16} {}", mark(c.status), c.name, c.detail)?;
        }
    }
    Ok(())
}

fn print_doctor(out: &mut impl Write, r: &DoctorReport) -> io::Result<()> {
    let mark = |s: CheckStatus| match s {
        CheckStatus::Pass => "pass",
        CheckStatus::Warn => "WARN",
        CheckStatus::Fail => "FAIL",
    };
    for c in &r.checks {
        writeln!(out, "{:<4} {:<28} {}", mark(c.status), c.name, c.detail)?;
        if let Some(fix) = &c.fix {
            writeln!(out, "     {:<28} -> {fix}", "")?;
        }
    }
    let n = |s| r.checks.iter().filter(|c| c.status == s).count();
    writeln!(
        out,
        "{} pass, {} warn, {} fail",
        n(CheckStatus::Pass),
        n(CheckStatus::Warn),
        n(CheckStatus::Fail)
    )
}

fn write_schemas(dir: Option<&std::path::Path>, out: &mut impl Write) -> anyhow::Result<()> {
    let schemas = loker::contract_schemas();
    match dir {
        Some(dir) => {
            std::fs::create_dir_all(dir)?;
            for (name, schema) in &schemas {
                std::fs::write(
                    dir.join(name),
                    format!("{}\n", serde_json::to_string_pretty(schema)?),
                )?;
            }
            write_stderr_line(format!(
                "wrote {} schemas to {}",
                schemas.len(),
                dir.display()
            ));
        }
        None => {
            let all: serde_json::Map<String, serde_json::Value> = schemas
                .into_iter()
                .map(|(n, s)| (n.to_string(), s))
                .collect();
            print_json(out, &all)?;
        }
    }
    Ok(())
}

fn ingest_line(s: &loker_core::model::IngestStats) -> String {
    format!(
        "fetched {}, new {}, updated {}, unchanged {}, merged {}, ambiguous {}, \
         closed {}, reopened {}, held {}, skipped {}",
        s.fetched,
        s.new,
        s.updated,
        s.unchanged,
        s.merged,
        s.ambiguous,
        s.closed,
        s.reopened,
        s.held,
        s.skipped
    )
}

fn print_ingest_all(out: &mut impl Write, r: &IngestAllReport) -> io::Result<()> {
    for o in &r.sources {
        match (&o.stats, &o.error) {
            (Some(s), _) => writeln!(out, "{}: {}", o.source, ingest_line(s))?,
            (None, Some(e)) => writeln!(out, "{}: FAILED: {e}", o.source)?,
            (None, None) => {}
        }
    }
    if let Some(roles) = &r.roles {
        write!(out, "roles: ")?;
        print_enrich(out, roles)?;
    }
    Ok(())
}
