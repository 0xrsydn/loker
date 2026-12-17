use loker_core::model::{Elsewhere, Method, Period, Scope, SourceKind, Workplace};
use loker_sources::Source;
use loker_sources::lokerid::transform;
use serde_json::{Value, json};

fn raw() -> Value {
    json!({
        "id": 15900001,
        "slug": "staf-admin-dokumen-pt-contoh-jakarta-selatan",
        "company_name": "PT Contoh",
        "title": "Staff Admin Dokumen",
        "category": "Staf Admin",
        "level": { "id": 7442, "name": "Staff / Officer", "slug": "staff-officer" },
        "categories": [{
            "id": 10,
            "name": "Staf Admin",
            "slug": "staf-admin",
            "parent": { "id": 11, "name": "Administrasi", "slug": "administrasi" }
        }],
        "locations": [{
            "id": 20,
            "name": "Jakarta Selatan",
            "slug": "jakarta-selatan",
            "parent": { "id": 21, "name": "DKI Jakarta", "slug": "jakarta" }
        }],
        "types": [{ "id": 7262, "name": "Full Time", "slug": "purna-waktu" }],
        "job_skills": [{ "id": 1, "name": "Administrasi", "slug": "administrasi" }],
        "job_location_type": { "id": 1, "name": "Dikantor", "slug": "dikantor" },
        "is_remote": false,
        "is_hide_salary": false,
        "salary_min": 4000000,
        "salary_max": 5000000,
        "location": "Jakarta Selatan",
        "post_date": "2026-12-16 09:00:00",
        "published_at": "2026-12-16 09:05:00",
        "job_type": "Full Time",
        "job_description": "<p>Manage office documents.</p>",
        "qualifications": "<p>Know filing.</p>",
        "responsibilities": "<p>File things.</p>",
        "job_benefits": "BPJS",
        "content": "Manage office documents.",
        "ld_json": {
            "datePosted": "2026-12-16T09:05:00+07:00",
            "description": "<p>Manage <strong>office</strong> documents.</p><ul><li>Filing</li></ul>"
        }
    })
}

#[test]
fn a_lokerid_job_says_where_it_is_and_who_may_apply() {
    let cases = [
        (
            "remote",
            "Remote",
            true,
            Workplace::Remote,
            None,
            Elsewhere::Excluded,
            Scope::Countries,
        ),
        (
            "dikantor",
            "Dikantor",
            false,
            Workplace::Onsite,
            Some("Jakarta Selatan"),
            Elsewhere::Excluded,
            Scope::Onsite,
        ),
        (
            "hybrid",
            "Hybrid",
            false,
            Workplace::Hybrid,
            Some("Jakarta Selatan"),
            Elsewhere::Excluded,
            Scope::Hybrid,
        ),
    ];
    for (slug, name, is_remote, workplace, onsite_city, elsewhere, scope) in cases {
        let mut input = raw();
        input["job_location_type"] = json!({ "id": 1, "name": name, "slug": slug });
        input["is_remote"] = json!(is_remote);
        let job = transform(input).unwrap();
        let e = &job.eligibility;
        assert_eq!(e.workplace, workplace, "{slug}");
        assert_eq!(e.elsewhere, elsewhere, "{slug}");
        assert_eq!(e.countries, vec!["ID".to_string()], "{slug}");
        assert_eq!(e.onsite_city.as_deref(), onsite_city, "{slug}");
        assert_eq!(e.scope(), scope, "{slug}");
        assert_eq!(e.method, Method::Source);
        assert_eq!(e.confidence, 0.9);
        assert_eq!(e.raw.as_deref(), Some("Jakarta Selatan"));
        assert!(e.evidence.is_some());
        assert_eq!(job.source_id, "lokerid");
        assert_eq!(job.source_job_id, "15900001");
        assert_eq!(job.title, "Staff Admin Dokumen");
        assert_eq!(job.company, "PT Contoh");
        assert!(job.seniority.is_none());
        assert_eq!(job.category.as_deref(), Some("Administrasi; Staf Admin"));
        assert_eq!(job.employment_type.as_deref(), Some("full_time"));
        assert_eq!(job.tech_tags, ["administrasi"]);
        assert_eq!(
            job.canonical_url,
            "https://www.loker.id/administrasi/staf-admin/staf-admin-dokumen-pt-contoh-jakarta-selatan.html"
        );
        assert_eq!(job.source_url, job.canonical_url);
        assert_eq!(job.apply_url.as_deref(), Some(job.canonical_url.as_str()));
        assert_eq!(job.expires_at, None);
        assert!(job.visa.is_none());
        assert!(job.experience.is_none());
    }
}

#[test]
fn lokerid_workplace_handles_conflicts_and_missing_fields() {
    let mut conflict = raw();
    conflict["is_remote"] = json!(true);
    assert_eq!(
        transform(conflict).unwrap().eligibility.workplace,
        Workplace::Remote
    );
    let mut hybrid_remote = raw();
    hybrid_remote["job_location_type"] = json!({ "id": 3, "name": "Hybrid", "slug": "hybrid" });
    hybrid_remote["is_remote"] = json!(true);
    assert_eq!(
        transform(hybrid_remote).unwrap().eligibility.workplace,
        Workplace::Hybrid
    );
    let mut missing = raw();
    let obj = missing.as_object_mut().unwrap();
    obj.remove("job_location_type");
    obj.remove("is_remote");
    let e = transform(missing).unwrap().eligibility;
    assert_eq!(e.workplace, Workplace::Unknown);
    assert_eq!(e.scope(), Scope::Unknown);
    assert_eq!(e.confidence, 0.5);
    assert!(e.onsite_city.is_none());
    let mut junior = raw();
    junior["level"] = json!({ "name": "Junior / Entry Level", "slug": "junior-entry-level" });
    let job = transform(junior).unwrap();
    assert_eq!(job.seniority.as_deref(), Some("junior / entry level"));
}

#[test]
fn lokerid_pay_is_idr_per_month_unless_hidden() {
    let job = transform(raw()).unwrap();
    let pay = job.pay.unwrap();
    assert_eq!(pay.base.len(), 1);
    let base = &pay.base[0];
    assert_eq!(base.currency, "IDR");
    assert_eq!(base.period, Some(Period::Month));
    assert_eq!(base.min, Some(4_000_000.0));
    assert_eq!(base.max, Some(5_000_000.0));
    let mut hidden = raw();
    hidden["is_hide_salary"] = json!(true);
    assert!(transform(hidden).unwrap().pay.is_none());
}

#[test]
fn lokerid_dates_are_ld_json_or_jakarta_time() {
    let at = |v: Value| transform(v).unwrap().posted_at.unwrap().to_rfc3339();
    let mut input = raw();
    assert_eq!(at(input.clone()), "2026-12-16T02:05:00+00:00");
    input.as_object_mut().unwrap().remove("ld_json");
    assert_eq!(at(input.clone()), "2026-12-16T02:05:00+00:00");
    input.as_object_mut().unwrap().remove("published_at");
    assert_eq!(at(input), "2026-12-16T02:00:00+00:00");
}

#[test]
fn lokerid_description_prefers_ld_json_and_falls_back_to_sections() {
    let job = transform(raw()).unwrap();
    let md = job.description_md.unwrap();
    assert!(md.contains("Filing"), "{md}");
    assert!(md.contains("office"), "{md}");
    assert!(!md.contains("Know filing."), "{md}");
    let mut sections = raw();
    sections["ld_json"]
        .as_object_mut()
        .unwrap()
        .remove("description");
    let job = transform(sections).unwrap();
    let md = job.description_md.unwrap();
    for part in [
        "Manage office documents.",
        "Know filing.",
        "File things.",
        "BPJS",
    ] {
        assert!(md.contains(part), "{part}: {md}");
    }
    assert_eq!(
        md.matches("Manage office documents.").count(),
        1,
        "job_description and content should not duplicate: {md}"
    );
}

#[test]
fn lokerid_maps_employment_types_categories_and_urls() {
    let types = [
        ("Full Time", Some("full_time")),
        ("Part Time", Some("part_time")),
        ("Kontrak", Some("contract")),
        ("Magang", Some("internship")),
        ("Freelance", Some("contract")),
        ("Unknown", Some("unknown")),
    ];
    for (name, expected) in types {
        let mut input = raw();
        input["types"] = json!([{ "name": name }]);
        assert_eq!(
            transform(input).unwrap().employment_type.as_deref(),
            expected,
            "{name}"
        );
    }
    let mut fallback = raw();
    fallback["types"] = json!([]);
    fallback["job_type"] = json!("Full Time");
    assert_eq!(
        transform(fallback).unwrap().employment_type.as_deref(),
        Some("full_time")
    );
    let mut no_parent = raw();
    no_parent["categories"] = json!([{ "name": "Staf Admin", "slug": "staf-admin" }]);
    let job = transform(no_parent).unwrap();
    assert_eq!(job.category.as_deref(), Some("Staf Admin"));
    assert_eq!(
        job.canonical_url,
        "https://www.loker.id/staf-admin/staf-admin-dokumen-pt-contoh-jakarta-selatan.html"
    );
    let mut fallback = raw();
    fallback["categories"] = json!([{
        "slug": "staf-admin",
        "parent": { "slug": "administrasi" }
    }]);
    let job = transform(fallback).unwrap();
    assert_eq!(job.category.as_deref(), Some("Staf Admin"));
    let mut many = raw();
    many["categories"] = json!([
        {
            "name": "Staf Admin",
            "slug": "staf-admin",
            "parent": { "slug": "administrasi" }
        },
        { "name": "Administrasi", "slug": "administrasi" }
    ]);
    assert_eq!(
        transform(many).unwrap().category.as_deref(),
        Some("Staf Admin; Administrasi")
    );
}

#[test]
fn lokerid_is_a_partial_indonesian_aggregator() {
    let source = Source::parse("lokerid").unwrap();
    assert_eq!(source.id(), "lokerid");
    assert_eq!(source.kind(), SourceKind::Aggregator);
    assert_eq!(source.host(), "www.loker.id");
    assert!(!source.remote_only());
    assert!(!source.supports_country());
    assert!(!source.dated_by_age());
    assert!(source.complete_id(&raw()).is_none());
    assert!(source.posting_country(&Value::Null).is_none());
    assert!(source.board().is_none());
}
