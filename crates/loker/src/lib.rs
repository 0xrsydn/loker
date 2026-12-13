pub mod mcp;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{DateTime, Utc};

use loker_core::api::{
    self, CONTRACT_VERSION, DiscoverParams, DiscoverReport, DoctorReport, Error, GetJobsParams,
    GetJobsResult, IngestAllReport, IngestParams, RoleEnrichReport, RolesResult, SearchParams,
    SearchResult, SourcesEval, Stats, VerifyParams, VerifyReport,
};
use loker_core::board::Board;
use loker_core::config::{self, Config, DecisionsConfig};
use loker_core::home::db_path;
use loker_core::model::IngestStats;
use loker_core::role_model::{self, LocalRoleModel};
use loker_core::store::{JobStatus, ReadOnlyError, Store};
use loker_sources::HttpClient;

pub struct App {
    home: PathBuf,
    store: Store,
    http: OnceLock<HttpClient>,
}

impl App {
    pub async fn open(home: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            home: home.to_path_buf(),
            store: Store::open(&db_path(home)).await?,
            http: OnceLock::new(),
        })
    }

    pub async fn open_read_only(db: &Path, readers: u32) -> Result<Self, ReadOnlyError> {
        Ok(Self {
            home: db.parent().unwrap_or(Path::new(".")).to_path_buf(),
            store: Store::open_read_only(db, readers).await?,
            http: OnceLock::new(),
        })
    }

    pub async fn data_version(&self) -> api::Result<Option<DateTime<Utc>>> {
        Ok(self.store.data_version().await?)
    }

    pub async fn job_status(&self, id: &str) -> api::Result<JobStatus> {
        Ok(self.store.job_status(id).await?)
    }

    pub async fn job_description(&self, id: &str) -> api::Result<Option<String>> {
        Ok(self.store.job_description(id).await?)
    }

    pub async fn live_source_count(&self) -> api::Result<u32> {
        Ok(self.store.live_source_count().await?)
    }

    pub async fn close(&self) {
        self.store.close().await;
    }

    pub async fn search_jobs(&self, p: SearchParams) -> api::Result<SearchResult> {
        api::search_jobs(&self.store, p).await
    }

    pub async fn get_jobs(&self, p: GetJobsParams) -> api::Result<GetJobsResult> {
        api::get_jobs(&self.store, p).await
    }

    pub fn list_roles(&self) -> RolesResult {
        api::list_roles()
    }

    pub async fn stats(&self) -> api::Result<Stats> {
        api::stats(&self.store).await
    }

    pub async fn sources_eval(&self) -> api::Result<SourcesEval> {
        api::sources_eval(&self.store).await
    }

    pub async fn ingest(&self, p: IngestParams) -> api::Result<IngestStats> {
        let company_logos = self.config()?.is_some_and(|c| c.company_logos);
        loker_sources::ingest(&self.store, self.http()?, p, company_logos).await
    }

    pub async fn ingest_all(&self) -> api::Result<IngestAllReport> {
        let (config, notice) = match self.config()? {
            Some(c) => (c, None),
            None => (config::starter(), Some(config::STARTER_NOTICE.to_string())),
        };
        let mut sources: Vec<IngestParams> = config.enabled().flat_map(|s| s.params()).collect();
        if config.discovery.ingest {
            sources.extend(self.discovered_boards(&config).await?);
        }
        let mut report =
            loker_sources::ingest_all(&self.store, self.http()?, sources, config.company_logos)
                .await?;
        report.notice = notice;
        if let Some(label) = provider_label(&config.providers) {
            report.roles = Some(
                match self
                    .enrich_configured(&config.providers, usize::MAX, false)
                    .await
                {
                    Ok(r) => r,
                    Err(e) => RoleEnrichReport {
                        contract_version: CONTRACT_VERSION,
                        model: label,
                        errors: vec![e.to_string()],
                        ..Default::default()
                    },
                },
            );
        }
        Ok(report)
    }

    pub async fn enrich_roles(
        &self,
        limit: Option<usize>,
        model_override: Option<String>,
        all_remote: bool,
    ) -> api::Result<RoleEnrichReport> {
        let mut providers = self.config()?.map(|c| c.providers).unwrap_or_default();
        if let Some(model) = model_override {
            config::check_remote_model(&model)
                .map_err(|e| Error::Invalid(format!("--model: {e}")))?;
            let configured = providers.enabled_decisions().cloned();
            providers.decisions = Some(DecisionsConfig::remote(
                model,
                configured.as_ref().map_or_else(
                    || config::DEFAULT_DECISIONS_PATH.to_string(),
                    |d| d.path.clone(),
                ),
                configured.and_then(|d| d.escalate_below),
            ));
            providers.jev = None;
        }
        if provider_label(&providers).is_none() {
            return Err(Error::Invalid(format!(
                "no [providers.local] or [providers.decisions] in {} and no --model (see `loker config init`)",
                config::path(&self.home).display()
            )));
        }
        self.enrich_configured(&providers, limit.unwrap_or(usize::MAX), all_remote)
            .await
    }

    async fn enrich_configured(
        &self,
        providers: &config::Providers,
        limit: usize,
        all_remote: bool,
    ) -> api::Result<RoleEnrichReport> {
        let remote = providers.enabled_decisions();
        let local_limit = if remote.is_some() { usize::MAX } else { limit };
        let local = match providers.enabled_local() {
            Some(l) => {
                let model = LocalRoleModel::load(l.model_path(&self.home).as_deref())
                    .map_err(|e| Error::Invalid(format!("{e:#}")))?;
                Some(self.store.enrich_roles_local(&model, local_limit).await?)
            }
            None => None,
        };
        let Some(remote) = remote else {
            let local = local.expect("a provider is enabled");
            return Ok(RoleEnrichReport {
                contract_version: CONTRACT_VERSION,
                model: local.model,
                asked: local.asked,
                answered: local.answered,
                local_answered: local.answered,
                reclassified: local.reclassified,
                ..Default::default()
            });
        };
        let Some(local) = local else {
            return self.enrich_with(remote, limit, None).await;
        };
        let escalate_below = if all_remote {
            None
        } else {
            Some(
                remote
                    .escalate_below
                    .unwrap_or(config::DEFAULT_ESCALATE_BELOW),
            )
            .filter(|&t| t < 1.0)
        };
        let mut report = match self.enrich_with(remote, limit, escalate_below).await {
            Ok(r) => r,
            Err(e) => RoleEnrichReport {
                contract_version: CONTRACT_VERSION,
                model: remote.model.clone(),
                errors: vec![e.to_string()],
                ..Default::default()
            },
        };
        report.local_answered = local.answered;
        report.reclassified += local.reclassified;
        Ok(report)
    }

    async fn enrich_with(
        &self,
        remote: &DecisionsConfig,
        limit: usize,
        escalate_below: Option<f64>,
    ) -> api::Result<RoleEnrichReport> {
        let key = std::env::var("OPENROUTER_API_KEY")
            .ok()
            .filter(|k| !k.is_empty())
            .ok_or_else(|| Error::Invalid("OPENROUTER_API_KEY is not set".into()))?;
        loker_sources::decisions::enrich_roles(
            &self.store,
            self.http()?,
            &remote.model,
            &remote.path,
            &key,
            limit,
            escalate_below,
        )
        .await
        .map_err(Error::Internal)
    }

    pub async fn verify(&self, p: VerifyParams) -> api::Result<VerifyReport> {
        let config = self.config()?;
        let configured = |id: &str| {
            config
                .as_ref()
                .and_then(|c| c.sources.iter().find(|s| s.id == id))
                .map(|s| s.params())
        };
        let plain = |id: String| IngestParams {
            source: id,
            ..Default::default()
        };
        let targets = if !p.sources.is_empty() {
            p.sources
                .into_iter()
                .flat_map(|id| configured(&id).unwrap_or_else(|| vec![plain(id)]))
                .collect()
        } else if let Some(c) = &config {
            c.enabled().flat_map(|s| s.params()).collect()
        } else {
            self.store
                .source_ids()
                .await?
                .into_iter()
                .map(plain)
                .collect()
        };
        loker_sources::verify(self.http()?, targets).await
    }

    async fn discovered_boards(&self, config: &Config) -> api::Result<Vec<IngestParams>> {
        let declared: BTreeSet<String> = config
            .sources
            .iter()
            .map(|s| Board::from_id(&s.id).map_or_else(|| s.id.clone(), |b| b.key()))
            .collect();
        Ok(self
            .store
            .live_boards()
            .await?
            .into_iter()
            .filter(|(b, _)| !declared.contains(&b.key()))
            .map(|(b, company)| IngestParams {
                source: b.to_string(),
                company,
                ..Default::default()
            })
            .collect())
    }

    pub async fn discover(&self, p: DiscoverParams) -> api::Result<DiscoverReport> {
        loker_sources::discover::discover(&self.store, self.http()?, p).await
    }

    pub fn config_check(&self) -> api::Result<Option<Vec<config::SourceStatus>>> {
        Ok(self.config()?.map(|c| c.check(&known_source)))
    }

    pub async fn doctor(&self, live: bool) -> api::Result<DoctorReport> {
        let config = config::load(&self.home).map_err(|e| format!("{e:#}"));
        let known = |id: &str| {
            loker_sources::Source::parse(id)
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        let report = api::doctor(&self.store, &self.home, config.clone(), &known).await?;
        if !live {
            return Ok(report);
        }
        let config = config.ok().flatten().unwrap_or_else(config::starter);
        let targets = config.enabled().flat_map(|s| s.params()).collect();
        let verified = loker_sources::verify(self.http()?, targets).await?;
        Ok(report.extend(api::live_checks(&verified)))
    }

    fn http(&self) -> api::Result<&HttpClient> {
        if let Some(client) = self.http.get() {
            return Ok(client);
        }
        let client = loker_sources::http_client()?;
        Ok(self.http.get_or_init(|| client))
    }

    pub fn config(&self) -> api::Result<Option<Config>> {
        config::load(&self.home).map_err(|e| Error::Invalid(format!("{e:#}")))
    }

    pub fn home(&self) -> &Path {
        &self.home
    }
}

fn provider_label(providers: &config::Providers) -> Option<String> {
    providers
        .enabled_decisions()
        .map(|d| d.model.clone())
        .or_else(|| {
            providers
                .enabled_local()
                .map(|_| role_model::LOCAL_PREFIX.trim_end_matches('/').to_string())
        })
}

fn known_source(id: &str) -> Result<(), String> {
    loker_sources::Source::parse(id)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn contract_schemas() -> Vec<(&'static str, serde_json::Value)> {
    use loker_core::model::IngestStats;
    macro_rules! schema {
        ($t:ty) => {
            serde_json::to_value(schemars::schema_for!($t)).expect("schema serializes")
        };
    }
    vec![
        ("search_params.json", schema!(SearchParams)),
        ("search_result.json", schema!(SearchResult)),
        ("get_jobs_params.json", schema!(GetJobsParams)),
        ("get_jobs_result.json", schema!(GetJobsResult)),
        ("list_roles_result.json", schema!(RolesResult)),
        ("role_enrich_report.json", schema!(RoleEnrichReport)),
        ("stats.json", schema!(Stats)),
        ("sources_eval.json", schema!(SourcesEval)),
        ("ingest_params.json", schema!(IngestParams)),
        ("ingest_stats.json", schema!(IngestStats)),
        ("ingest_all_report.json", schema!(IngestAllReport)),
        ("verify_params.json", schema!(VerifyParams)),
        ("verify_report.json", schema!(VerifyReport)),
        ("doctor_report.json", schema!(DoctorReport)),
        ("discover_params.json", schema!(DiscoverParams)),
        ("discover_report.json", schema!(DiscoverReport)),
    ]
}
