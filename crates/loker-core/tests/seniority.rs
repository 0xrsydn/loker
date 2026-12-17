use loker_core::model::Seniority::{self, *};
use loker_core::normalize::seniority;

#[test]
fn seniority_rules() {
    let cases: &[(&str, Option<&str>, Option<Seniority>)] = &[
        ("Senior Software Engineer", None, Some(Senior)),
        ("Sr. Backend Developer", None, Some(Senior)),
        ("Software Engineer, New Grad", None, Some(Junior)),
        ("Jr Frontend Developer", None, Some(Junior)),
        ("Software Engineer, Internship", None, Some(Intern)),
        ("Staff Engineer - Agentic AI", None, Some(Lead)),
        ("Senior/Staff Software Engineer", None, Some(Lead)),
        ("Head of Engineering", None, Some(Executive)),
        ("AI Engineer (Mid-Level)", None, Some(Mid)),
        (
            "Staff Engineer - Backend/Kotlin",
            Some("senior"),
            Some(Lead),
        ),
        (
            "Full Stack Developer Intern",
            Some("entry-level"),
            Some(Intern),
        ),
        ("Backend Engineer", Some("Mid-level"), Some(Mid)),
        ("Data Engineer", Some("entry-level, junior"), Some(Junior)),
        ("Operations", Some("Executive"), Some(Executive)),
        ("Member of Technical Staff", None, None),
        (
            "B2B Lead Generation Specialist",
            Some("mid-level"),
            Some(Mid),
        ),
        ("Account Executive", None, None),
        ("Staff Accountant", None, None),
        ("Staff Admin Dokumen", None, None),
        ("Staff IT", None, None),
        ("Staff Admin", None, None),
        ("Staf Administrasi Keuangan", None, None),
        ("Staff Penjualan", None, None),
        ("Staff Software Engineer", None, Some(Lead)),
        ("Staff Sales Engineer", None, Some(Lead)),
        ("Staff IT Security Engineer", None, Some(Lead)),
        ("Staff Marketing Manager", None, Some(Lead)),
        ("Staff HR Business Partner", None, Some(Lead)),
        ("Staff Legal Counsel", None, Some(Lead)),
        ("Leading Backend Engineer", None, None),
        ("Backend Engineer", None, None),
    ];
    for (title, stated, want) in cases {
        assert_eq!(seniority(*stated, title), *want, "{title} / {stated:?}");
    }
}
