use std::fmt;

use percent_encoding::percent_decode_str;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Ats {
    Ashby,
    Breezy,
    Greenhouse,
    Lever,
    Recruitee,
    SmartRecruiters,
    Workable,
}

impl Ats {
    pub const ALL: [Ats; 7] = [
        Ats::Ashby,
        Ats::Breezy,
        Ats::Greenhouse,
        Ats::Lever,
        Ats::Recruitee,
        Ats::SmartRecruiters,
        Ats::Workable,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Ats::Ashby => "ashby",
            Ats::Breezy => "breezy",
            Ats::Greenhouse => "greenhouse",
            Ats::Lever => "lever",
            Ats::Recruitee => "recruitee",
            Ats::SmartRecruiters => "smartrecruiters",
            Ats::Workable => "workable",
        }
    }

    pub fn parse(s: &str) -> Option<Ats> {
        Ats::ALL.into_iter().find(|a| a.as_str() == s)
    }

    pub fn slug_ignores_case(self) -> bool {
        !matches!(self, Ats::Lever)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BoardStatus {
    Unchecked,
    Live,
    Empty,
    Missing,
    Private,
}

impl BoardStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            BoardStatus::Unchecked => "unchecked",
            BoardStatus::Live => "live",
            BoardStatus::Empty => "empty",
            BoardStatus::Missing => "missing",
            BoardStatus::Private => "private",
        }
    }

    pub fn parse(s: &str) -> Option<BoardStatus> {
        [
            BoardStatus::Unchecked,
            BoardStatus::Live,
            BoardStatus::Empty,
            BoardStatus::Missing,
            BoardStatus::Private,
        ]
        .into_iter()
        .find(|b| b.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardCheck {
    pub slug: String,
    pub status: BoardStatus,
    pub jobs: Option<u32>,
    pub company: Option<Company>,
}

impl BoardCheck {
    pub fn answered(
        slug: String,
        open: bool,
        jobs: Option<u32>,
        company: Option<Company>,
    ) -> BoardCheck {
        let status = match &company {
            _ if !open => BoardStatus::Empty,
            Some(c) if c.names_a_private_board() => BoardStatus::Private,
            _ => BoardStatus::Live,
        };
        BoardCheck {
            slug,
            status,
            jobs,
            company,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Company {
    pub name: String,
    pub website: Option<String>,
}

const PRIVATE_BOARD_PHRASES: &[&str] = &[
    "internal job",
    "internal jobs",
    "internal board",
    "internal employees",
    "internal vacancies",
    "internal mobility",
    "internal candidates",
    "internal only",
    "internal postings",
    "referrals only",
    "referral only",
    "referral board",
    "referral job board",
    "employee referral",
    "alumni network",
    "alumni job board",
    "talent community",
    "talent network",
    "talent pool",
    "invitation only",
    "linkedin",
    "third party job",
    "job links only",
    "integration sandbox",
    "test board",
    "do not use",
];

const NAME_PREFIXES: &[&str] = &["careers at ", "jobs at ", "working at ", "work at "];

const NAME_SUFFIXES: &[&str] = &[
    "career opportunities",
    "careers marketplace",
    "careers page",
    "careers site",
    "career site",
    "early careers",
    "early career",
    "company website",
    "job board",
    "jobs board",
    "careers",
];

const NAME_EDGES: &[char] = &[' ', '-', '|', ':', ',', '`', '\'', '"', '·', '–', '—'];

impl Company {
    pub fn new(name: &str, website: Option<&str>) -> Option<Company> {
        let name = crate::normalize::decode_entities(name.trim());
        let cleaned = clean_name(&name);
        let name = if cleaned.is_empty() {
            name.trim_matches(NAME_EDGES).to_string()
        } else {
            cleaned
        };
        (!name.is_empty()).then(|| Company {
            name,
            website: website
                .map(str::trim)
                .filter(|w| w.starts_with("http"))
                .map(String::from),
        })
    }

    pub fn names_a_private_board(&self) -> bool {
        let words: Vec<String> = self
            .name
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect();
        let text = format!(" {} ", words.join(" "));
        text != " linkedin "
            && (text.ends_with(" internal ")
                || text.ends_with(" private ")
                || PRIVATE_BOARD_PHRASES
                    .iter()
                    .any(|p| text.contains(&format!(" {p} "))))
    }
}

fn clean_name(name: &str) -> String {
    let mut name = name.trim_matches(NAME_EDGES);
    let lower = name.to_lowercase();
    if let Some(p) = NAME_PREFIXES.iter().find(|p| lower.starts_with(**p))
        && lower.len() == name.len()
    {
        name = name[p.len()..].trim_matches(NAME_EDGES);
    }
    loop {
        let lower = name.to_lowercase();
        let Some(suffix) = NAME_SUFFIXES.iter().find(|s| {
            lower.len() == name.len()
                && lower.strip_suffix(**s).is_some_and(|rest| {
                    rest.is_empty() || rest.ends_with(|c: char| !c.is_alphanumeric())
                })
        }) else {
            break;
        };
        name = name[..name.len() - suffix.len()].trim_matches(NAME_EDGES);
    }
    name.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Board {
    pub ats: Ats,
    pub slug: String,
}

impl fmt::Display for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.ats.as_str(), self.slug)
    }
}

pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.trim() == slug
        && !slug
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '?' | '#' | '%'))
}

impl Board {
    pub fn new(ats: Ats, slug: &str) -> Option<Board> {
        valid_slug(slug).then(|| Board {
            ats,
            slug: slug.to_string(),
        })
    }

    pub fn from_id(id: &str) -> Option<Board> {
        let (ats, slug) = id.split_once(':')?;
        Board::new(Ats::parse(ats)?, slug)
    }

    pub fn key(&self) -> String {
        let slug = if self.ats.slug_ignores_case() {
            self.slug.to_lowercase()
        } else {
            self.slug.clone()
        };
        format!("{}:{slug}", self.ats.as_str())
    }

    pub fn from_url(raw: &str) -> Option<Board> {
        let url = web_url(raw)?;
        let host = url.host_str()?.trim_start_matches("www.");
        let segments: Vec<String> = url
            .path_segments()?
            .filter(|s| !s.is_empty())
            .map(|s| percent_decode_str(s).decode_utf8_lossy().into_owned())
            .collect();
        let segment = |i: usize| segments.get(i).map(String::as_str);
        let query = |name: &str| {
            url.query_pairs()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
        };
        let (ats, slug) = match host {
            "jobs.ashbyhq.com" => (
                Ats::Ashby,
                page_slug(segment(0)?, &["api", "b", "meeting"])?,
            ),
            "api.ashbyhq.com" => match (segment(0)?, segment(1)?) {
                ("posting-api", "job-board") => (Ats::Ashby, segment(2)?.to_string()),
                _ => return None,
            },
            "boards.greenhouse.io"
            | "job-boards.greenhouse.io"
            | "boards.eu.greenhouse.io"
            | "job-boards.eu.greenhouse.io" => match segment(0)? {
                "embed" => (Ats::Greenhouse, query("for")?),
                first => (Ats::Greenhouse, page_slug(first, &["api", "v1"])?),
            },
            "boards-api.greenhouse.io" | "boards-api.eu.greenhouse.io" | "api.greenhouse.io" => {
                match (segment(0)?, segment(1)?) {
                    ("v1", "boards") => (Ats::Greenhouse, segment(2)?.to_string()),
                    _ => return None,
                }
            }
            "jobs.lever.co" | "jobs.eu.lever.co" => (Ats::Lever, page_slug(segment(0)?, &[])?),
            "api.lever.co" | "api.eu.lever.co" => match (segment(0)?, segment(1)?) {
                ("v0", "postings") => (Ats::Lever, segment(2)?.to_string()),
                _ => return None,
            },
            "jobs.smartrecruiters.com" | "careers.smartrecruiters.com" => (
                Ats::SmartRecruiters,
                page_slug(segment(0)?, SMARTRECRUITERS_PATHS)?,
            ),
            "api.smartrecruiters.com" => match (segment(0)?, segment(1)?) {
                ("v1", "companies") => (Ats::SmartRecruiters, segment(2)?.to_string()),
                _ => return None,
            },
            "apply.workable.com" => match segment(0)? {
                "api" => match (segment(1)?, segment(2)?, segment(3)?) {
                    ("v1", "widget", "accounts") => (Ats::Workable, segment(4)?.to_lowercase()),
                    ("v3", "accounts", account) => (Ats::Workable, account.to_lowercase()),
                    _ => return None,
                },
                first => (
                    Ats::Workable,
                    page_slug(first, WORKABLE_PATHS)?.to_lowercase(),
                ),
            },
            _ => {
                if let Some(sub) = host.strip_suffix(".recruitee.com")
                    && !sub.contains('.')
                    && !RECRUITEE_HOSTS.contains(&sub)
                {
                    (Ats::Recruitee, sub.to_string())
                } else if let Some(sub) = host.strip_suffix(".breezy.hr")
                    && !sub.contains('.')
                    && !BREEZY_HOSTS.contains(&sub)
                {
                    (Ats::Breezy, sub.to_string())
                } else {
                    return None;
                }
            }
        };
        Board::new(ats, &slug)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GreenhouseJob {
    pub host: String,
    pub id: u64,
}

impl GreenhouseJob {
    pub fn from_url(raw: &str) -> Option<GreenhouseJob> {
        let url = web_url(raw)?;
        let host = url.host_str()?.to_lowercase();
        if host == "greenhouse.io" || host.ends_with(".greenhouse.io") {
            return None;
        }
        let id = url
            .query_pairs()
            .find(|(k, _)| k == "gh_jid")?
            .1
            .parse()
            .ok()?;
        Some(GreenhouseJob { host, id })
    }

    pub fn slug_guesses(&self) -> Vec<String> {
        let labels: Vec<&str> = self.host.split('.').collect();
        let named = |ls: &[&str]| -> Vec<String> {
            ls.iter()
                .filter(|l| !CAREERS_HOST_WORDS.contains(l))
                .map(|l| l.to_string())
                .collect()
        };
        let mut names = named(&labels[..labels.len().saturating_sub(1)]);
        if names.is_empty() {
            names = named(&labels[labels.len().saturating_sub(1)..]);
        }
        let mut guesses: Vec<String> = Vec::new();
        for name in names {
            let bare = std::iter::once(name.clone())
                .chain(std::iter::once(name.replace('-', "")))
                .chain(CAREERS_NAME_SUFFIXES.iter().filter_map(|s| {
                    name.strip_suffix(s)
                        .filter(|rest| rest.len() >= 2)
                        .map(String::from)
                }));
            for guess in bare {
                if valid_slug(&guess) && !guesses.contains(&guess) {
                    guesses.push(guess);
                }
            }
        }
        guesses.truncate(GUESSES_PER_HOST);
        guesses
    }
}

const GUESSES_PER_HOST: usize = 4;

const CAREERS_HOST_WORDS: &[&str] = &[
    "www", "careers", "career", "jobs", "job", "explore", "apply", "boards", "about", "app",
    "work", "join", "hiring", "talent", "en", "us",
];

const CAREERS_NAME_SUFFIXES: &[&str] = &["careers", "jobs", "hq", "inc"];

fn web_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    let url = Url::parse(raw)
        .ok()
        .filter(|u| u.has_host())
        .or_else(|| Url::parse(&format!("https://{raw}")).ok())?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

const BREEZY_HOSTS: &[&str] = &[
    "www",
    "api",
    "app",
    "gallery-cdn",
    "cdn",
    "blog",
    "help",
    "support",
    "status",
    "docs",
    "developers",
    "resources",
    "marketing",
    "partners",
    "assets",
    "static",
    "mail",
    "login",
    "signup",
    "go",
    "info",
];

const RECRUITEE_HOSTS: &[&str] = &[
    "www",
    "api",
    "app",
    "blog",
    "help",
    "support",
    "status",
    "docs",
    "developers",
    "partners",
    "marketplace",
    "academy",
    "community",
    "cdn",
    "static",
    "assets",
    "mail",
    "go",
    "info",
    "learn",
    "careers",
    "integrations",
];

const SMARTRECRUITERS_PATHS: &[&str] = &["oneclick-ui", "sr-jobs", "api", "static", "ni"];

const WORKABLE_PATHS: &[&str] = &[
    "api", "j", "embed", "widget", "static", "assets", "login", "auth", "admin",
];

const FILE_EXTENSIONS: [&str; 9] = [
    ".txt", ".xml", ".ico", ".js", ".css", ".png", ".svg", ".json", ".html",
];

fn page_slug(first: &str, reserved: &[&str]) -> Option<String> {
    let lower = first.to_lowercase();
    let not_a_board = reserved.contains(&lower.as_str())
        || lower.starts_with('_')
        || FILE_EXTENSIONS.iter().any(|e| lower.ends_with(e));
    (!not_a_board).then(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_urls_name_one_board() {
        let cases: &[(&str, Option<&str>)] = &[
            (
                "https://jobs.ashbyhq.com/Hippocratic%20AI/c8e7cb17-1934-499d-8f0b-7a5976a8ffd2",
                Some("ashby:Hippocratic AI"),
            ),
            (
                "https://jobs.ashbyhq.com/Ampersand",
                Some("ashby:Ampersand"),
            ),
            (
                "https://jobs.ashbyhq.com/openai/3a9c/application?utm_source=x",
                Some("ashby:openai"),
            ),
            (
                "https://api.ashbyhq.com/posting-api/job-board/ramp?includeCompensation=true",
                Some("ashby:ramp"),
            ),
            ("https://jobs.ashbyhq.com/api/non-user-graphql", None),
            ("https://jobs.ashbyhq.com/robots.txt", None),
            ("https://jobs.ashbyhq.com/_next/static/x.js", None),
            ("https://jobs.ashbyhq.com/", None),
            (
                "http://boards.greenhouse.io/stripe",
                Some("greenhouse:stripe"),
            ),
            (
                "https://job-boards.greenhouse.io/stripe/jobs/8172510?gh_src=abc",
                Some("greenhouse:stripe"),
            ),
            (
                "https://job-boards.eu.greenhouse.io/celonis/jobs/123",
                Some("greenhouse:celonis"),
            ),
            (
                "https://boards.greenhouse.io/embed/job_app?for=figma&token=55",
                Some("greenhouse:figma"),
            ),
            (
                "https://boards.greenhouse.io/embed/job_board?for=Asana",
                Some("greenhouse:Asana"),
            ),
            ("https://boards.greenhouse.io/embed/job_app?token=55", None),
            (
                "https://boards-api.greenhouse.io/v1/boards/datadog/jobs?content=true",
                Some("greenhouse:datadog"),
            ),
            ("https://boards.greenhouse.io/sitemap.xml", None),
            (
                "https://jobs.lever.co/palantir/6ed76ce8-4156-4b60-b120-403538bd66cd/apply",
                Some("lever:palantir"),
            ),
            ("https://jobs.eu.lever.co/Pigment", Some("lever:Pigment")),
            (
                "https://api.lever.co/v0/postings/palantir?mode=json",
                Some("lever:palantir"),
            ),
            ("jobs.lever.co/apryse", Some("lever:apryse")),
            ("https://www.jobs.lever.co/apryse", Some("lever:apryse")),
            ("https://jobs.lever.co/a%2Fb/1", None),
            (
                "https://bunq.recruitee.com/o/senior-copywriter-1",
                Some("recruitee:bunq"),
            ),
            (
                "https://Bunq.recruitee.com/api/offers/",
                Some("recruitee:bunq"),
            ),
            ("https://www.recruitee.com/pricing", None),
            ("https://recruitee.com/", None),
            ("https://api.recruitee.com/c/1", None),
            ("https://a.b.recruitee.com/o/x", None),
            (
                "https://jobs.smartrecruiters.com/BoschGroup/744000163514929-estagio",
                Some("smartrecruiters:BoschGroup"),
            ),
            (
                "https://careers.smartrecruiters.com/Visa",
                Some("smartrecruiters:Visa"),
            ),
            (
                "https://api.smartrecruiters.com/v1/companies/BoschGroup/postings?limit=1",
                Some("smartrecruiters:BoschGroup"),
            ),
            (
                "https://jobs.smartrecruiters.com/oneclick-ui/company/BoschGroup/publication/1",
                None,
            ),
            ("https://jobs.smartrecruiters.com/", None),
            (
                "https://apply.workable.com/huggingface/",
                Some("workable:huggingface"),
            ),
            (
                "https://apply.workable.com/HuggingFace/j/81B46579FE/apply/",
                Some("workable:huggingface"),
            ),
            (
                "https://apply.workable.com/api/v1/widget/accounts/HuggingFace?details=true",
                Some("workable:huggingface"),
            ),
            (
                "https://apply.workable.com/api/v3/accounts/huggingface/jobs",
                Some("workable:huggingface"),
            ),
            ("https://apply.workable.com/j/81B46579FE", None),
            ("https://apply.workable.com/api/v1/jobs", None),
            ("https://apply.workable.com/robots.txt", None),
            ("https://apply.workable.com/", None),
            ("https://workable.com/huggingface", None),
            ("https://example.com/jobs.lever.co/apryse", None),
            ("https://notjobs.lever.co/apryse", None),
            ("ftp://jobs.lever.co/apryse", None),
            ("not a url", None),
        ];
        for (url, want) in cases {
            let got = Board::from_url(url).map(|b| b.to_string());
            assert_eq!(got.as_deref(), *want, "{url}");
        }
    }

    #[test]
    fn a_greenhouse_job_on_a_company_site_names_its_board_slugs_to_try() {
        type JobAndGuesses = Option<(u64, &'static [&'static str])>;
        let cases: &[(&str, JobAndGuesses)] = &[
            (
                "https://stripe.com/jobs/search?gh_jid=8399913",
                Some((8399913, &["stripe"])),
            ),
            (
                "https://careers.datadoghq.com/detail/7012345/?gh_jid=7012345",
                Some((7012345, &["datadoghq", "datadog"])),
            ),
            (
                "https://www.pinterestcareers.com/jobs/?gh_jid=8268342",
                Some((8268342, &["pinterestcareers", "pinterest"])),
            ),
            (
                "https://www.coalitioninc.com/careers?gh_jid=5",
                Some((5, &["coalitioninc", "coalition"])),
            ),
            (
                "https://about.nextdoor.com/careers/?gh_jid=1",
                Some((1, &["nextdoor"])),
            ),
            (
                "https://instacart.careers/job/?gh_jid=2",
                Some((2, &["instacart"])),
            ),
            (
                "https://careers.godaddy/x?gh_jid=3",
                Some((3, &["godaddy"])),
            ),
            (
                "https://jobs.sofi-tech.com/?gh_jid=4",
                Some((4, &["sofi-tech", "sofitech"])),
            ),
            (
                "https://job-boards.greenhouse.io/stripe/jobs/1?gh_jid=1",
                None,
            ),
            ("https://stripe.com/jobs/search?gh_jid=abc", None),
            ("https://stripe.com/jobs/search", None),
            ("ftp://stripe.com/?gh_jid=1", None),
        ];
        for (url, want) in cases {
            let got = GreenhouseJob::from_url(url).map(|j| (j.id, j.slug_guesses()));
            let want = want.map(|(id, slugs)| (id, slugs.iter().map(|s| s.to_string()).collect()));
            assert_eq!(got, want, "{url}");
        }
    }

    #[test]
    fn a_board_named_for_insiders_or_a_mirror_is_private() {
        let cases = [
            ("Referrals Only", true),
            ("Home Chef (Internal Employees)", true),
            ("Acorn Health - Internal", true),
            ("Jumia Internal Mobility Board", true),
            ("Stone - Linkedin", true),
            ("SingleStore-LinkedIn", true),
            ("Third-Party Job Posts", true),
            ("Scout Motors Talent Community", true),
            ("EVG Hidden (Job Links Only)", true),
            ("Businessolver - Invitation Only Job Board", true),
            ("Campus Private Job Board", true),
            ("Internal Job Board", true),
            ("LinkedIn", false),
            ("HiddenLayer", false),
            ("SandboxAQ", false),
            ("Alumni Ventures", false),
            ("Internal Medicine Partners", false),
            ("Human Agency", false),
        ];
        for (name, private) in cases {
            let company = Company::new(name, None).unwrap();
            assert_eq!(company.names_a_private_board(), private, "{name}");
        }
    }

    #[test]
    fn a_company_name_loses_its_careers_page_wording() {
        let cases = [
            ("Kaseya Careers", Some("Kaseya")),
            ("Careers at Eucalyptus", Some("Eucalyptus")),
            ("Five Rings LLC - Careers", Some("Five Rings LLC")),
            (
                "Eye Care Partners Career Opportunities",
                Some("Eye Care Partners"),
            ),
            (
                "Alpha Financial Markets Consulting - Early Careers",
                Some("Alpha Financial Markets Consulting"),
            ),
            ("LP Careers Page", Some("LP")),
            ("Raft Company Website", Some("Raft")),
            ("Cobblestone Energy`", Some("Cobblestone Energy")),
            ("AT&amp;T", Some("AT&T")),
            ("Careers", Some("Careers")),
            ("Bluecareers", Some("Bluecareers")),
            ("MrBeast Contract Jobs", Some("MrBeast Contract Jobs")),
            ("  ", None),
        ];
        for (raw, want) in cases {
            let got = Company::new(raw, None).map(|c| c.name);
            assert_eq!(got.as_deref(), want, "{raw}");
        }
    }

    #[test]
    fn keys_ignore_case_only_where_the_ats_does() {
        let cases = [
            ("ashby:Hippocratic AI", "ashby:hippocratic ai"),
            ("greenhouse:Stripe", "greenhouse:stripe"),
            ("lever:Palantir", "lever:Palantir"),
            ("recruitee:Bunq", "recruitee:bunq"),
            ("smartrecruiters:BoschGroup", "smartrecruiters:boschgroup"),
            ("workable:HuggingFace", "workable:huggingface"),
        ];
        for (id, key) in cases {
            assert_eq!(Board::from_id(id).unwrap().key(), key, "{id}");
        }
        assert_eq!(Board::from_id("nosuchats:x"), None);
        assert_eq!(Board::from_id("ashby: padded"), None);
    }
}
