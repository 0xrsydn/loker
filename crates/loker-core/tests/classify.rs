mod common;

use common::job;
use loker_core::classify::classify;
use loker_core::model::Scope;
use loker_core::role::{Modifier, Role, Role::*, RoleMethod};

struct Case {
    title: &'static str,
    category: Option<&'static str>,
    description: Option<&'static str>,
    primary: Option<Role>,
    secondary: &'static [Role],
    modifiers: &'static [Modifier],
}

const fn t(title: &'static str, primary: Option<Role>) -> Case {
    Case {
        title,
        category: None,
        description: None,
        primary,
        secondary: &[],
        modifiers: &[],
    }
}

#[test]
fn roles_from_titles_categories_and_descriptions() {
    use Modifier::*;
    let cases = [
        t("Senior Backend Engineer", Some(Backend)),
        t("Full-Stack Developer", Some(Fullstack)),
        t("Staff Site Reliability Engineer", Some(Infrastructure)),
        t("Platform Engineer (Kubernetes)", Some(Infrastructure)),
        t(
            "ML Inference Engineer (vLLM / TensorRT)",
            Some(MlInfrastructure),
        ),
        t(
            "Senior Machine Learning Engineer, Ranking",
            Some(MlEngineering),
        ),
        t("Software Engineer, Agents", Some(AiEngineering)),
        t("Research Engineer - Post-training", Some(Research)),
        t("Senior Data Scientist", Some(DataScience)),
        t("Analytics Engineer", Some(DataEngineering)),
        t("Product Data Analyst", Some(DataAnalysis)),
        t("Senior Product Manager, Growth", Some(ProductManagement)),
        t(
            "Technical Program Manager – Security",
            Some(ProgramManagement),
        ),
        t("Senior Product Designer", Some(ProductDesign)),
        t("Sr. UX Researcher", Some(UxResearch)),
        t("Brand Designer", Some(BrandDesign)),
        t("Product Marketing Manager", Some(ProductMarketing)),
        t("Enterprise Account Executive", Some(Sales)),
        t("Sales Solutions Engineer", Some(SalesEngineering)),
        t("Customer Success Manager", Some(CustomerSuccess)),
        t("Senior Support Engineer", Some(TechnicalSupport)),
        t(
            "Customer Service Representative (Spanish/English)",
            Some(CustomerSupport),
        ),
        t("Developer Advocate", Some(Devrel)),
        t("Technical Writer", Some(TechnicalWriting)),
        t("Senior QA Engineer (Rust/Java)", Some(Qa)),
        t("Firmware Engineer", Some(Embedded)),
        t("Principal Hardware Engineer", Some(Hardware)),
        t("Corporate Recruiter", Some(Recruiting)),
        t("HR Business Partner", Some(People)),
        t("KYB Compliance Analyst", Some(Compliance)),
        t("Commercial Legal Counsel", Some(Legal)),
        t("FP&A Manager", Some(Finance)),
        t("Executive Assistant", Some(Admin)),
        t("Chief of Staff", Some(BusinessOperations)),
        t("Online English Teacher", Some(Education)),
        t("Clinical Trial Manager", Some(Healthcare)),
        t(
            "Remote AI Training - $20/hr - United States",
            Some(AiTraining),
        ),
        t("Hardware Expert", Some(AiTraining)),
        Case {
            secondary: &[Fullstack],
            modifiers: &[Founding],
            ..t("Founding Product Engineer", Some(ProductEngineer))
        },
        Case {
            modifiers: &[ForwardDeployed],
            ..t("Forward Deployed AI Engineer", Some(AiEngineering))
        },
        Case {
            modifiers: &[ForwardDeployed],
            ..t(
                "Deployment Strategist - US Government",
                Some(SalesEngineering),
            )
        },
        Case {
            modifiers: &[Founding],
            ..t("Founding Design Engineer", Some(DesignEngineer))
        },
        Case {
            secondary: &[Backend],
            ..t("Backend / Infrastructure Engineer", Some(Infrastructure))
        },
        Case {
            secondary: &[AiEngineering],
            ..t(
                "Engineering Manager, Applied AI",
                Some(EngineeringManagement),
            )
        },
        t("Data Engineer, Marketing Analytics", Some(DataEngineering)),
        t("Member of Technical Staff", Some(Software)),
        t("Mechanical Design Engineer", Some(Hardware)),
        t("Production Engineer", Some(Infrastructure)),
        t("Product Security Engineer", Some(Security)),
        t("Civil Engineer", None),
        t("B2B Lead Generation Specialist", Some(Marketing)),
        t("Line Cook", None),
        Case {
            category: Some("DevOps and Sysadmin"),
            ..t("Software Engineer", Some(Infrastructure))
        },
        Case {
            category: Some("Delta"),
            modifiers: &[ForwardDeployed],
            ..t("Forward Deployed Software Engineer", Some(Software))
        },
        Case {
            category: Some("Data Science"),
            ..t("Associate", Some(Data))
        },
        Case {
            category: Some("Engineering; Core Engineering"),
            modifiers: &[Founding],
            ..t("Founding Engineer", Some(Software))
        },
        t("Market Surveillance Investigator", Some(Compliance)),
        Case {
            category: Some("Back-End Programming"),
            ..t("Senior Frontend Engineer", Some(Frontend))
        },
        Case {
            category: Some("Sales"),
            ..t("Software Engineer", Some(Software))
        },
        Case {
            description: Some("We're hiring a data engineer to own our pipelines."),
            ..t("Member of Technical Staff", Some(DataEngineering))
        },
    ];
    let mut failures = Vec::new();
    for c in &cases {
        let mut j = job("wwr", "x", "Co", c.title, Scope::Worldwide, 0.9);
        j.category = c.category.map(str::to_string);
        j.description_md = c.description.map(str::to_string);
        let got = classify(&j);
        let ok = match (&got, c.primary) {
            (None, None) => true,
            (Some(r), Some(p)) => {
                r.primary == p && r.secondary == c.secondary && r.modifiers == c.modifiers
            }
            _ => false,
        };
        if !ok {
            failures.push(format!(
                "{:?} (category {:?}): want {:?} {:?} {:?}, got {:?}",
                c.title,
                c.category,
                c.primary,
                c.secondary,
                c.modifiers,
                got.map(|r| (r.primary, r.secondary, r.modifiers, r.evidence))
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn indonesian_titles_categories_and_general_jobs() {
    let cases = [
        t("Staff Admin Dokumen", Some(Admin)),
        t("Staf Admin", Some(Admin)),
        t("Admin Gudang", Some(Admin)),
        t("Administrasi", Some(Admin)),
        t("Sekretaris", Some(Admin)),
        t("Tata Usaha", Some(Admin)),
        t("Asisten Pribadi", Some(Admin)),
        t("Resepsionis", Some(Admin)),
        t("Admin Pajak", Some(Finance)),
        t("Staff Administrasi Keuangan", Some(Finance)),
        t("Staf Administrasi Keuangan", Some(Finance)),
        t("Akuntansi", Some(Finance)),
        t("Akuntan", Some(Finance)),
        t("Staf Pajak", Some(Finance)),
        t("Pembukuan", Some(Finance)),
        t("Salesman", Some(Sales)),
        t("Staff Penjualan", Some(Sales)),
        t("Manajer Pemasaran", Some(Marketing)),
        t("Media Sosial", Some(Marketing)),
        t("Hubungan Masyarakat", Some(Marketing)),
        t("Konten Kreator", Some(Marketing)),
        t("Layanan Pelanggan", Some(CustomerSupport)),
        t("Hubungan Pelanggan", Some(CustomerSupport)),
        t("Customer Relation", Some(CustomerSupport)),
        t("HRD", Some(People)),
        t("Staff SDM", Some(People)),
        t("Sumber Daya Manusia", Some(People)),
        t("Personalia", Some(People)),
        t("Rekrutmen", Some(Recruiting)),
        t("Rekruter", Some(Recruiting)),
        t("Staf Hukum", Some(Legal)),
        t("Pengacara", Some(Legal)),
        t("Advokat", Some(Legal)),
        t("Notaris", Some(Legal)),
        t("Guru", Some(Education)),
        t("Dosen", Some(Education)),
        t("Pengajar", Some(Education)),
        t("Tentor", Some(Education)),
        t("Perawat", Some(Healthcare)),
        t("Bidan", Some(Healthcare)),
        t("Dokter", Some(Healthcare)),
        t("Apoteker", Some(Healthcare)),
        t("Fisioterapis", Some(Healthcare)),
        t("Ahli Gizi", Some(Healthcare)),
        t("Nutrisi", Some(Healthcare)),
        t("Desain", Some(Design)),
        t("Desainer", Some(Design)),
        t("Koordinator Proyek", Some(ProgramManagement)),
        t("Manajer Proyek", Some(ProgramManagement)),
        t("Teknologi Informasi", Some(It)),
        t("Staff IT", Some(It)),
        Case {
            category: Some("Staf Admin"),
            ..t("Pegawai Baru", Some(Admin))
        },
        Case {
            category: Some("Administrasi"),
            ..t("Pegawai Baru", Some(Admin))
        },
        Case {
            category: Some("Sales / Penjualan"),
            ..t("Pegawai Baru", Some(Sales))
        },
        Case {
            category: Some("Penjualan"),
            ..t("Pegawai Baru", Some(Sales))
        },
        Case {
            category: Some("Penjualan / Pemasaran"),
            ..t("Pegawai Baru", Some(GoToMarket))
        },
        Case {
            category: Some("Pemasaran"),
            ..t("Pegawai Baru", Some(Marketing))
        },
        Case {
            category: Some("Media Sosial"),
            ..t("Pegawai Baru", Some(Marketing))
        },
        Case {
            category: Some("Hubungan Masyarakat"),
            ..t("Pegawai Baru", Some(Marketing))
        },
        Case {
            category: Some("Layanan Pelanggan"),
            ..t("Pegawai Baru", Some(CustomerSupport))
        },
        Case {
            category: Some("Customer Relation"),
            ..t("Pegawai Baru", Some(CustomerSupport))
        },
        Case {
            category: Some("HRD"),
            ..t("Pegawai Baru", Some(People))
        },
        Case {
            category: Some("Sumber Daya Manusia"),
            ..t("Pegawai Baru", Some(People))
        },
        Case {
            category: Some("Rekrutmen"),
            ..t("Pegawai Baru", Some(Recruiting))
        },
        Case {
            category: Some("Hukum"),
            ..t("Pegawai Baru", Some(Legal))
        },
        Case {
            category: Some("Pendidikan"),
            ..t("Pegawai Baru", Some(Education))
        },
        Case {
            category: Some("Kesehatan"),
            ..t("Pegawai Baru", Some(Healthcare))
        },
        Case {
            category: Some("Desain"),
            ..t("Pegawai Baru", Some(Design))
        },
        Case {
            category: Some("Akuntansi / Keuangan"),
            ..t("Pegawai Baru", Some(Finance))
        },
        Case {
            category: Some("Administrasi Keuangan"),
            ..t("Pegawai Baru", Some(Finance))
        },
        Case {
            category: Some("Koordinator Proyek"),
            ..t("Pegawai Baru", Some(ProgramManagement))
        },
        Case {
            category: Some("Teknologi Informasi"),
            ..t("Pegawai Baru", Some(It))
        },
        Case {
            category: Some("IT"),
            ..t("Pegawai Baru", Some(It))
        },
        t("Kasir", None),
        t("Kurir", None),
        t("Driver", None),
        t("Operator Produksi", None),
        t("Koki", None),
        t("Chef", None),
        t("Teknisi", None),
        t("Linux Admin", None),
        t("Database Admin", None),
        t("Network Admin", None),
        t("System Admin", None),
        t("Admin Portal Engineer", Some(Software)),
    ];
    let mut failures = Vec::new();
    for c in &cases {
        let mut j = job("lokerid", "x", "PT Contoh", c.title, Scope::Worldwide, 0.9);
        j.category = c.category.map(str::to_string);
        j.description_md = c.description.map(str::to_string);
        let got = classify(&j);
        let ok = match (&got, c.primary) {
            (None, None) => true,
            (Some(r), Some(p)) => {
                r.primary == p && r.secondary == c.secondary && r.modifiers == c.modifiers
            }
            _ => false,
        };
        if !ok {
            failures.push(format!(
                "{:?} (category {:?}): want {:?}, got {:?}",
                c.title,
                c.category,
                c.primary,
                got.map(|r| (r.primary, r.secondary, r.modifiers, r.evidence))
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn records_how_it_decided() {
    let mut j = job("wwr", "x", "Co", "Software Engineer", Scope::Worldwide, 0.9);
    j.category = Some("DevOps and Sysadmin".into());
    let r = classify(&j).unwrap();
    assert_eq!(r.method, RoleMethod::Category);
    assert_eq!(r.evidence.as_deref(), Some("category: DevOps and Sysadmin"));
    assert_eq!(r.version, loker_core::role::VERSION);
}

#[test]
fn a_model_answer_wins_unless_a_title_names_the_role_and_it_is_unsure() {
    use loker_core::classify::{RoleAnswer, classify_with};
    use loker_core::role_model::LOCAL_MIN_CONFIDENCE;
    let by = |model: &str, choice: &str, confidence: f64| RoleAnswer {
        model: model.into(),
        choice: choice.into(),
        confidence,
        top: vec![],
    };
    let answer = |choice: &str, confidence: f64| by("test", choice, confidence);
    let local = |choice: &str, confidence: f64| by("local/tfidf-v1", choice, confidence);
    let unsure = LOCAL_MIN_CONFIDENCE - 0.05;
    let with = |title: &str, category: Option<&str>, a: RoleAnswer| {
        let mut j = job("wwr", "x", "Co", title, Scope::Worldwide, 0.9);
        j.category = category.map(str::to_string);
        classify_with(&j, Some(&a)).map(|r| (r.primary, r.method, r.modifiers))
    };
    use Modifier::*;
    let cases = [
        (
            with(
                "Senior Software Engineer",
                None,
                answer("infrastructure", 0.4),
            ),
            Some((Infrastructure, RoleMethod::Model, vec![])),
        ),
        (
            with(
                "Founding GTM Lead",
                Some("Engineering"),
                answer("sales", 0.8),
            ),
            Some((Sales, RoleMethod::Model, vec![Founding])),
        ),
        (
            with(
                "Senior Backend Engineer",
                None,
                answer("infrastructure", 0.5),
            ),
            Some((Backend, RoleMethod::Title, vec![])),
        ),
        (
            with(
                "Deployment Strategist",
                None,
                answer("business_operations", 0.8),
            ),
            Some((BusinessOperations, RoleMethod::Model, vec![ForwardDeployed])),
        ),
        (with("Line Cook", None, answer("none", 0.9)), None),
        (
            with(
                "Senior Software Engineer",
                None,
                local("infrastructure", unsure),
            ),
            Some((Software, RoleMethod::Title, vec![])),
        ),
        (
            with(
                "Senior Software Engineer",
                None,
                answer("infrastructure", unsure),
            ),
            Some((Infrastructure, RoleMethod::Model, vec![])),
        ),
        (
            with(
                "Senior Software Engineer",
                None,
                local("infrastructure", LOCAL_MIN_CONFIDENCE),
            ),
            Some((Infrastructure, RoleMethod::Model, vec![])),
        ),
        (
            with("Barista", None, local("customer_support", unsure)),
            None,
        ),
        (
            with("Barista", None, answer("customer_support", unsure)),
            Some((CustomerSupport, RoleMethod::Model, vec![])),
        ),
    ];
    for (got, want) in cases {
        assert_eq!(got, want);
    }
}
