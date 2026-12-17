use loker_core::model::{Elsewhere, Method, Period, Scope, SourceKind, Workplace};
use loker_sources::Source;
use loker_sources::dealls::transform;
use serde_json::{Value, json};

fn raw() -> Value {
    json!({
        "id": "6ac761de4595b300124c72f9",
        "slug": "data-entry-86",
        "role": "Data Entry",
        "workplaceType": "onSite",
        "employmentTypes": ["fullTime"],
        "salaryType": "paid",
        "salaryRange": { "start": 5000000, "end": 6000000 },
        "publishedAt": "2026-12-16T09:00:00.000Z",
        "description": "<p>Enter data.</p>",
        "responsibilities": "<ul><li>Input records.</li></ul>",
        "requirements": "<ul><li>Know Excel.</li></ul>",
        "location": {
            "country": { "name": "Indonesia" },
            "city": { "name": "Jakarta Selatan" }
        },
        "city": { "name": "Jakarta Selatan" },
        "country": { "name": "Indonesia" },
        "jobRoleCategory": { "name": "Admin & Office Operations" },
        "jobRoleSubCategory": { "name": "Documentation & Data Administration" },
        "company": { "name": "PT Contoh", "slug": "pt-contoh", "sector": "Financial Investment" }
    })
}

#[test]
fn a_dealls_job_says_where_it_is_and_who_may_apply() {
    let cases = [
        (
            "remote",
            Workplace::Remote,
            None,
            Elsewhere::Excluded,
            Scope::Countries,
        ),
        (
            "onSite",
            Workplace::Onsite,
            Some("Jakarta Selatan"),
            Elsewhere::Excluded,
            Scope::Onsite,
        ),
        (
            "hybrid",
            Workplace::Hybrid,
            Some("Jakarta Selatan"),
            Elsewhere::Excluded,
            Scope::Hybrid,
        ),
    ];
    for (kind, workplace, onsite_city, elsewhere, scope) in cases {
        let mut input = raw();
        input["workplaceType"] = json!(kind);
        if kind == "remote" {
            let obj = input.as_object_mut().unwrap();
            obj.remove("location");
            obj.remove("city");
            obj.remove("country");
        }
        let job = transform(input).unwrap();
        let e = &job.eligibility;
        assert_eq!(e.workplace, workplace, "{kind}");
        assert_eq!(e.elsewhere, elsewhere, "{kind}");
        assert_eq!(e.countries, vec!["ID".to_string()], "{kind}");
        assert_eq!(e.onsite_city.as_deref(), onsite_city, "{kind}");
        assert_eq!(e.scope(), scope, "{kind}");
        assert_eq!(e.method, Method::Source);
        assert_eq!(e.confidence, 0.9);
        assert!(e.evidence.as_deref().unwrap().contains("workplaceType"));
    }
    let mut missing = raw();
    missing.as_object_mut().unwrap().remove("workplaceType");
    let e = transform(missing).unwrap().eligibility;
    assert_eq!(e.workplace, Workplace::Unknown);
    assert_eq!(e.scope(), Scope::Unknown);
    assert_eq!(e.confidence, 0.5);
    assert!(e.onsite_city.is_none());

    let mut country_as_city = raw();
    country_as_city["location"]["city"]["name"] = json!("Indonesia");
    country_as_city["city"]["name"] = json!("Indonesia");
    assert!(
        transform(country_as_city)
            .unwrap()
            .eligibility
            .onsite_city
            .is_none()
    );
}

#[test]
fn dealls_pay_is_idr_per_month_when_a_range_is_published() {
    let job = transform(raw()).unwrap();
    let pay = job.pay.unwrap();
    assert_eq!(pay.base.len(), 1);
    let base = &pay.base[0];
    assert_eq!(base.currency, "IDR");
    assert_eq!(base.period, Some(Period::Month));
    assert_eq!(base.min, Some(5_000_000.0));
    assert_eq!(base.max, Some(6_000_000.0));
    let mut hidden = raw();
    hidden["salaryRange"] = Value::Null;
    assert!(transform(hidden).unwrap().pay.is_none());
    for kind in ["unpaid", "negotiable"] {
        let mut unpaid = raw();
        unpaid["salaryType"] = json!(kind);
        assert!(transform(unpaid).unwrap().pay.is_none(), "{kind}");
    }
    let mut placeholder = raw();
    placeholder["salaryRange"] = json!({ "start": 1, "end": 1 });
    assert!(transform(placeholder).unwrap().pay.is_none());
}

#[test]
fn dealls_description_joins_the_sections_it_publishes() {
    let md = transform(raw()).unwrap().description_md.unwrap();
    for part in [
        "Enter data.",
        "Input records.",
        "Know Excel.",
        "Responsibilities",
        "Requirements",
    ] {
        assert!(md.contains(part), "{part}: {md}");
    }
    let mut sections = raw();
    sections["description"] = Value::Null;
    let md = transform(sections).unwrap().description_md.unwrap();
    assert!(!md.contains("Enter data."), "{md}");
    assert!(md.contains("Input records."), "{md}");
}

#[test]
fn dealls_maps_employment_types_categories_dates_and_urls() {
    let types = [
        ("fullTime", Some("full_time")),
        ("partTime", Some("part_time")),
        ("contract", Some("contract")),
        ("internship", Some("internship")),
        ("freelance", Some("contract")),
    ];
    for (kind, expected) in types {
        let mut input = raw();
        input["employmentTypes"] = json!([kind]);
        assert_eq!(
            transform(input).unwrap().employment_type.as_deref(),
            expected,
            "{kind}"
        );
    }
    let mut leading_empty = raw();
    leading_empty["employmentTypes"] = json!([" ", "fullTime"]);
    assert_eq!(
        transform(leading_empty).unwrap().employment_type.as_deref(),
        Some("full_time")
    );
    let mut empty = raw();
    empty["employmentTypes"] = json!([]);
    assert!(transform(empty).unwrap().employment_type.is_none());

    let job = transform(raw()).unwrap();
    assert_eq!(job.source_id, "dealls");
    assert_eq!(job.source_job_id, "6ac761de4595b300124c72f9");
    assert_eq!(job.title, "Data Entry");
    assert_eq!(job.company, "PT Contoh");
    assert!(job.seniority.is_none());
    assert_eq!(
        job.category.as_deref(),
        Some("Admin & Office Operations; Documentation & Data Administration")
    );
    assert_eq!(
        job.canonical_url,
        "https://dealls.com/loker/data-entry-86~pt-contoh"
    );
    assert_eq!(job.source_url, job.canonical_url);
    assert_eq!(job.apply_url.as_deref(), Some(job.canonical_url.as_str()));
    assert_eq!(
        job.posted_at.unwrap().to_rfc3339(),
        "2026-12-16T09:00:00+00:00"
    );
    assert!(job.tech_tags.is_empty());
    assert!(job.expires_at.is_none());
    assert!(job.visa.is_none());
    assert!(job.experience.is_none());

    let mut external = raw();
    external["externalPlatformApplyUrl"] = json!("https://careers.example/apply/1");
    assert_eq!(
        transform(external).unwrap().apply_url.as_deref(),
        Some("https://careers.example/apply/1")
    );
    let mut bad_external = raw();
    bad_external["externalPlatformApplyUrl"] = json!("N/A");
    assert_eq!(
        transform(bad_external).unwrap().apply_url.as_deref(),
        Some(job.canonical_url.as_str())
    );
    let mut empty_slug = raw();
    empty_slug["slug"] = json!("   ");
    assert!(transform(empty_slug).is_err());
}

#[test]
fn dealls_is_a_partial_indonesian_aggregator() {
    let source = Source::parse("dealls").unwrap();
    assert_eq!(source.id(), "dealls");
    assert_eq!(source.kind(), SourceKind::Aggregator);
    assert_eq!(source.host(), "api.sejutacita.id");
    assert!(!source.remote_only());
    assert!(!source.supports_country());
    assert!(!source.dated_by_age());
    assert!(source.board().is_none());
    assert!(source.complete_id(&raw()).is_none());
    assert!(source.posting_country(&Value::Null).is_none());
}
