use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Deserialize;

use crate::api::IngestParams;
use crate::board::Board;

pub const CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    #[serde(default)]
    pub company_logos: bool,
    #[serde(default)]
    pub sources: Vec<SourceConfig>,
    #[serde(default)]
    pub providers: Providers,
    #[serde(default)]
    pub discovery: Discovery,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    #[serde(default)]
    pub ingest: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Providers {
    pub decisions: Option<DecisionsConfig>,
    pub jev: Option<DecisionsConfig>,
    pub local: Option<LocalRoleConfig>,
}

impl Providers {
    pub fn enabled_decisions(&self) -> Option<&DecisionsConfig> {
        let on = |d: &&DecisionsConfig| d.enabled;
        self.decisions
            .as_ref()
            .filter(on)
            .or_else(|| self.jev.as_ref().filter(on))
    }

    pub fn enabled_jev(&self) -> Option<&DecisionsConfig> {
        self.enabled_decisions()
    }

    pub fn enabled_local(&self) -> Option<&LocalRoleConfig> {
        self.local.as_ref().filter(|l| l.enabled)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalRoleConfig {
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    pub path: Option<PathBuf>,
}

impl LocalRoleConfig {
    pub fn model_path(&self, home: &Path) -> Option<PathBuf> {
        self.path.as_ref().map(|p| home.join(p))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionsConfig {
    #[serde(default = "default_jev_model")]
    pub model: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    pub escalate_below: Option<f64>,
    #[serde(default = "default_decisions_path")]
    pub path: String,
}

pub type JevConfig = DecisionsConfig;

impl DecisionsConfig {
    pub fn remote(model: String, path: String, escalate_below: Option<f64>) -> Self {
        Self {
            model,
            enabled: true,
            escalate_below,
            path,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if let Some(v) = self.escalate_below
            && !(v.is_finite() && (0.0..=1.0).contains(&v))
        {
            return Err(format!("escalate_below = {v} is not between 0 and 1"));
        }
        check_remote_model(&self.model)?;
        if !self.path.starts_with('/') || self.path.contains(char::is_whitespace) {
            return Err(format!(
                "path = {:?} is not a URL path (e.g. {DEFAULT_DECISIONS_PATH:?})",
                self.path
            ));
        }
        Ok(())
    }
}

pub fn check_remote_model(model: &str) -> Result<(), String> {
    if model.trim().is_empty() || model.starts_with(crate::role_model::LOCAL_PREFIX) {
        return Err(format!(
            "model = {model:?} is not a remote Decisions model (e.g. \"cloudflare/clef\")"
        ));
    }
    Ok(())
}

pub const DEFAULT_ESCALATE_BELOW: f64 = 0.70;

pub const DEFAULT_JEV_MODEL: &str = "typesafe/jev-1.14-20261014";

pub const DEFAULT_DECISIONS_MODEL: &str = DEFAULT_JEV_MODEL;

pub const DEFAULT_DECISIONS_PATH: &str = "/api/alpha/decisions";

fn default_jev_model() -> String {
    DEFAULT_JEV_MODEL.into()
}

fn default_decisions_path() -> String {
    DEFAULT_DECISIONS_PATH.into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    pub id: String,
    pub pages: Option<u32>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub country: Vec<String>,
    pub company: Option<String>,
    pub remote: Option<bool>,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

impl SourceConfig {
    pub fn params(&self) -> Vec<IngestParams> {
        let one = |country: Option<String>| IngestParams {
            source: self.id.clone(),
            pages: self.pages,
            country,
            company: self.company.clone(),
            remote: self.remote,
        };
        if self.country.is_empty() {
            vec![one(None)]
        } else {
            self.country.iter().map(|c| one(Some(c.clone()))).collect()
        }
    }
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

impl Config {
    pub fn enabled(&self) -> impl Iterator<Item = &SourceConfig> {
        self.sources.iter().filter(|s| s.enabled)
    }
}

pub fn path(home: &Path) -> PathBuf {
    home.join("config.toml")
}

pub fn load(home: &Path) -> anyhow::Result<Option<Config>> {
    let path = path(home);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let config: Config =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    if config.version != CONFIG_VERSION {
        bail!(
            "{}: version {} is not supported (this loker reads version {CONFIG_VERSION})",
            path.display(),
            config.version
        );
    }
    let remote = [
        ("decisions", &config.providers.decisions),
        ("jev", &config.providers.jev),
    ];
    for (section, d) in remote {
        if let Some(Err(e)) = d.as_ref().map(DecisionsConfig::check) {
            bail!("{}: [providers.{section}] {e}", path.display());
        }
    }
    if remote
        .iter()
        .all(|(_, d)| d.as_ref().is_some_and(|d| d.enabled))
    {
        bail!(
            "{}: [providers.decisions] and [providers.jev] are both on; [providers.jev] is the old name, keep one",
            path.display()
        );
    }
    let mut seen = std::collections::BTreeSet::new();
    for s in &config.sources {
        let key = Board::from_id(&s.id).map_or_else(|| s.id.clone(), |b| b.key());
        if !seen.insert(key) {
            bail!("{}: source `{}` is listed twice", path.display(), s.id);
        }
    }
    Ok(Some(config))
}

pub fn template(country: Option<&str>) -> String {
    let Some(c) = country else {
        return TEMPLATE.to_string();
    };
    let text = TEMPLATE
        .replace(
            "# country = \"ID\"       # only jobs open to this country (worldwide + listed)",
            &format!("country = \"{c}\"         # only jobs open to this country (worldwide + listed)"),
        )
        .replace(
            "# [[sources]]\n# id = \"workable\"\n# pages = 10           # 20 jobs per page\n# country = \"PH\"       # only jobs Workable places in this country",
            &format!("[[sources]]\nid = \"workable\"\npages = 10             # 20 jobs per page\ncountry = \"{c}\"         # only jobs Workable places in this country"),
        );
    if c == "ID" {
        text.replace(
            "# [[sources]]\n# id = \"lokerid\"\n# pages = 3            # 21 jobs per page; at most 20 pages without a login",
            "[[sources]]\nid = \"lokerid\"\npages = 3             # 21 jobs per page; at most 20 pages without a login",
        )
        .replace(
            "# [[sources]]\n# id = \"dealls\"\n# pages = 3            # 55 jobs per page; each job adds one detail request",
            "[[sources]]\nid = \"dealls\"\npages = 3             # 55 jobs per page; each job adds one detail request",
        )
        .replace(
            "# [[sources]]\n# id = \"glints\"\n# pages = 1            # 100 jobs per sitemap file; first run also checks ~750 recent jobs",
            "[[sources]]\nid = \"glints\"\npages = 1              # 100 jobs per sitemap file; first run also checks ~750 recent jobs",
        )
    } else {
        text
    }
}

#[derive(Debug, Clone)]
pub struct SourceStatus {
    pub id: String,
    pub enabled: bool,
    pub error: Option<String>,
}

impl Config {
    pub fn check(&self, known: &dyn Fn(&str) -> Result<(), String>) -> Vec<SourceStatus> {
        self.sources
            .iter()
            .map(|s| SourceStatus {
                id: s.id.clone(),
                enabled: s.enabled,
                error: known(&s.id).err(),
            })
            .collect()
    }
}

pub const STARTER_NOTICE: &str = "no config.toml: using the starter sources (Himalayas, Jobicy, Remote OK, We Work Remotely); `loker config init --country <ISO code>` writes one you can edit";

pub fn init(home: &Path, country: Option<&str>) -> anyhow::Result<PathBuf> {
    let path = path(home);
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    let code = country
        .map(|c| {
            crate::country::to_alpha2(c)
                .ok_or_else(|| anyhow::anyhow!("unknown country `{c}` (use an ISO code, e.g. ID)"))
        })
        .transpose()?;
    std::fs::create_dir_all(home)?;
    std::fs::write(&path, template(code))?;
    Ok(path)
}

pub fn starter() -> Config {
    toml::from_str(TEMPLATE).expect("the template parses")
}

pub const TEMPLATE: &str = r#"# loker configuration: https://github.com/0xrsydn/loker
version = 1

# Optional: keep each job's company logo URL (`companyLogo`), where the source
# links one (Himalayas, Jobicy, Remote OK, We Work Remotely, Workable's search,
# Y Combinator, Breezy). Off by default; loker never fetches the image. Turning
# it on or off updates stored jobs at their next ingest.
# company_logos = true

# Each [[sources]] entry is one source, fetched by `loker ingest --all` and
# checked by `loker verify`. Unknown keys are errors.

[[sources]]
id = "himalayas"
pages = 3              # 20 jobs per page
# country = "ID"       # only jobs open to this country (worldwide + listed)

[[sources]]
id = "jobicy"

[[sources]]
id = "remoteok"

[[sources]]
id = "weworkremotely"

# Loker.id: on-site, hybrid and remote jobs in Indonesia.
# [[sources]]
# id = "lokerid"
# pages = 3            # 21 jobs per page; at most 20 pages without a login

# Dealls: on-site, hybrid and remote jobs in Indonesia.
# [[sources]]
# id = "dealls"
# pages = 3            # 55 jobs per page; each job adds one detail request

# Glints: Indonesian jobs from the newest sitemap files plus recent search.
# [[sources]]
# id = "glints"
# pages = 1            # 100 jobs per sitemap file; first run also checks ~750 recent jobs

# Workable's job search across every company on Workable: remote jobs only.
# Not a published API (the one jobs.workable.com uses), so it is opt-in.
# [[sources]]
# id = "workable"
# pages = 10           # 20 jobs per page
# country = "PH"       # only jobs Workable places in this country; or a list: ["PH", "ID"]

# A company's own board: greenhouse:<slug>, ashby:<slug>, lever:<site>,
# breezy:<slug>, recruitee:<slug>, smartrecruiters:<company>, workable:<account>,
# or a custom careers page publishing Schema.org JobPosting JSON-LD: jsonld:<url>.
# [[sources]]
# id = "ashby:clera"
# company = "Clera"    # display name; Ashby and Lever only give the slug
# enabled = false      # keep it listed but skip it
#
# A remote-first company whose postings list where you can be based:
# [[sources]]
# id = "greenhouse:binance"
# remote = true        # every job is remote; its locations are where you can work from

# Boards `loker discover` found (Common Crawl, a list) and checked live:
# ingest them all too, except those listed above, enabled or not.
# [discovery]
# ingest = true

# Optional: a small role classifier built into loker classifies job roles
# offline, free and in microseconds a job. `loker ingest --all` runs it after
# the sources; `loker roles enrich` runs it alone.
# [providers.local]
# path = "role-model.lkrm"   # default: the model built into loker

# Optional: a model on OpenRouter's Decisions API classifies job roles the
# title rules can't place, cached per job: Jev (TypeSafe, about $0.0001 a
# job), Cloudflare's Clef, Google's Gemini Decision, ... `loker ingest --all`
# runs it after the sources; `loker roles enrich` runs it alone, and `loker
# roles enrich --model <id>` tries another model for one run. Needs
# OPENROUTER_API_KEY in the environment. With [providers.local] on too, the
# model is asked only about jobs the local model is less sure of than
# escalate_below; without [providers.local], or with escalate_below = 1.0
# (or `loker roles enrich --all-remote`), it is asked about every job.
# [providers.jev] still works: it is the old name of this section.
# [providers.decisions]
# model = "typesafe/jev-1.14-20261014"   # or "cloudflare/clef", "cloudflare/clef-flash", "google/gemini-decision-1"
# escalate_below = 0.70
# path = "/api/alpha/decisions"
"#;

#[cfg(test)]
mod tests {
    #[test]
    fn a_country_turns_on_its_searches() {
        let c: super::Config = toml::from_str(&super::template(Some("PH"))).unwrap();
        let get = |id: &str| c.sources.iter().find(|s| s.id == id).unwrap();
        assert_eq!(get("himalayas").country, ["PH"]);
        assert_eq!(get("workable").country, ["PH"]);
        assert!(c.sources.iter().all(|s| s.id != "lokerid"));
        assert!(c.sources.iter().all(|s| s.id != "dealls"));
        assert!(c.sources.iter().all(|s| s.id != "glints"));
        let id: super::Config = toml::from_str(&super::template(Some("ID"))).unwrap();
        assert!(id.sources.iter().any(|s| s.id == "lokerid"));
        assert!(id.sources.iter().any(|s| s.id == "dealls"));
        let glints = id.sources.iter().find(|s| s.id == "glints").unwrap();
        assert_eq!(glints.pages, Some(1));
        assert_eq!(super::template(Some("PH")).matches("or a list").count(), 1);
        let many: super::Config = toml::from_str(
            "version = 1\n[[sources]]\nid = \"workable\"\ncountry = [\"PH\", \"ID\"]\n",
        )
        .unwrap();
        let fetches = many.sources[0].params();
        assert_eq!(
            fetches
                .iter()
                .map(|p| p.country.as_deref())
                .collect::<Vec<_>>(),
            [Some("PH"), Some("ID")]
        );
        assert_eq!(super::starter().sources.len(), 4);
    }

    #[test]
    fn company_logos_are_off_unless_turned_on() {
        let parse = |text: &str| toml::from_str::<super::Config>(text).map(|c| c.company_logos);
        assert!(!super::starter().company_logos);
        assert!(!parse(&super::template(Some("ID"))).unwrap());
        let on = super::TEMPLATE.replace("# company_logos = true", "company_logos = true");
        assert_ne!(on, super::TEMPLATE);
        assert!(parse(&on).unwrap());
        assert!(!parse("version = 1\ncompany_logos = false\n").unwrap());
        assert!(parse("version = 1\ncompany_logo = true\n").is_err());
        assert!(parse("version = 1\ncompany_logos = \"yes\"\n").is_err());
        assert!(parse("version = 1\n[discovery]\ncompany_logos = true\n").is_err());
    }

    #[test]
    fn a_board_is_listed_twice_when_its_ats_reads_both_ids_as_one() {
        let home = std::env::temp_dir().join(format!("loker-config-twice-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let load = |a: &str, b: &str| {
            let text =
                format!("version = 1\n[[sources]]\nid = \"{a}\"\n[[sources]]\nid = \"{b}\"\n");
            std::fs::write(home.join("config.toml"), text).unwrap();
            super::load(&home)
        };
        assert!(load("greenhouse:Stripe", "greenhouse:stripe").is_err());
        assert!(load("ashby:Hippocratic AI", "ashby:hippocratic ai").is_err());
        assert!(load("lever:Palantir", "lever:palantir").is_ok());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn escalate_below_is_a_probability() {
        let home =
            std::env::temp_dir().join(format!("loker-config-escalate-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let load = |providers: &str| {
            std::fs::write(
                home.join("config.toml"),
                format!("version = 1\n{providers}"),
            )
            .unwrap();
            super::load(&home).map(|c| c.unwrap().providers)
        };
        for ok in ["0.0", "0.7", "1.0"] {
            let p = load(&format!("[providers.jev]\nescalate_below = {ok}\n")).unwrap();
            assert_eq!(
                p.enabled_jev().unwrap().escalate_below,
                Some(ok.parse().unwrap())
            );
        }
        for bad in ["-0.1", "1.5", "nan", "inf"] {
            assert!(
                load(&format!("[providers.jev]\nescalate_below = {bad}\n")).is_err(),
                "{bad}"
            );
        }
        let p = load("[providers.local]\npath = \"m.lkrm\"\n").unwrap();
        assert_eq!(
            p.enabled_local().unwrap().model_path(&home),
            Some(home.join("m.lkrm"))
        );
        assert!(
            load("[providers.local]\nenabled = false\n")
                .unwrap()
                .enabled_local()
                .is_none()
        );
        assert!(load("[providers.local]\nmodel = \"x\"\n").is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_decisions_provider_is_any_remote_model() {
        let home =
            std::env::temp_dir().join(format!("loker-config-decisions-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let load = |providers: &str| {
            std::fs::write(
                home.join("config.toml"),
                format!("version = 1\n{providers}"),
            )
            .unwrap();
            super::load(&home).map(|c| c.unwrap().providers)
        };
        let p = load(
            "[providers.decisions]\nmodel = \"cloudflare/clef\"\npath = \"/api/v2/decisions\"\n",
        )
        .unwrap();
        let d = p.enabled_decisions().unwrap();
        assert_eq!(
            (d.model.as_str(), d.path.as_str(), d.escalate_below),
            ("cloudflare/clef", "/api/v2/decisions", None)
        );
        let p = load("[providers.jev]\n").unwrap();
        let d = p.enabled_decisions().unwrap();
        assert_eq!(
            (d.model.as_str(), d.path.as_str()),
            (
                super::DEFAULT_DECISIONS_MODEL,
                super::DEFAULT_DECISIONS_PATH
            )
        );
        assert!(load("[providers.decisions]\n[providers.jev]\n").is_err());
        let p = load("[providers.decisions]\nmodel = \"google/gemini-decision-1\"\n[providers.jev]\nenabled = false\n")
            .unwrap();
        assert_eq!(
            p.enabled_decisions().unwrap().model,
            "google/gemini-decision-1"
        );
        for bad in [
            "path = \"api/alpha/decisions\"",
            "path = \"/api/alpha decisions\"",
            "model = \"local/tfidf-v1\"",
            "model = \" \"",
        ] {
            assert!(
                load(&format!("[providers.decisions]\n{bad}\n")).is_err(),
                "{bad}"
            );
            assert!(load(&format!("[providers.jev]\n{bad}\n")).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&home).unwrap();
    }
}
