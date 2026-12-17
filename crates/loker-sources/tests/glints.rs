use loker_core::model::{
    Elsewhere, ExperienceMethod, Method, Period, Scope, SourceKind, Workplace,
};
use loker_sources::Source;
use loker_sources::glints::transform;
use serde_json::{Value, json};

fn raw() -> Value {
    let description = json!({
        "blocks": [
            {"type": "header-two", "text": "Requirements", "depth": 0},
            {"type": "unordered-list-item", "text": "Drive safely", "depth": 0},
            {"type": "unstyled", "text": "", "depth": 0},
            {"type": "unstyled", "text": "Build things.", "depth": 0}
        ],
        "entityMap": {}
    });
    json!({
        "id": "c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f",
        "title": "Driver",
        "status": "OPEN",
        "type": "FULL_TIME",
        "workArrangementOption": "ONSITE",
        "isRemote": false,
        "shouldShowSalary": true,
        "salaries": [
            {
                "CurrencyCode": "IDR",
                "salaryMode": "MONTH",
                "salaryType": "BASIC",
                "minAmount": 5000000,
                "maxAmount": 6000000
            },
            {
                "CurrencyCode": "IDR",
                "salaryMode": "MONTH",
                "salaryType": "BONUS",
                "minAmount": 1000000,
                "maxAmount": 2000000
            }
        ],
        "descriptionJsonString": description.to_string(),
        "createdAt": "2026-12-17T02:13:54.139483Z",
        "expiryDate": "2027-01-17",
        "minYearsOfExperience": 1,
        "maxYearsOfExperience": 3,
        "country": {"code": "ID", "name": "Indonesia"},
        "location": {
            "name": "Cilandak",
            "formattedName": "Cilandak",
            "level": 4,
            "countryCode": "ID",
            "parents": [
                {"name": "Jakarta Selatan", "formattedName": "Jakarta Selatan", "level": 3},
                {"name": "DKI Jakarta", "formattedName": "DKI Jakarta", "level": 2},
                {"name": "Indonesia", "formattedName": "Indonesia", "level": 1}
            ]
        },
        "skills": [
            {"mustHave": true, "skill": {"name": "Delivery"}},
            {"mustHave": false, "skill": {"name": "Driving"}}
        ],
        "company": {"id": "ed9814cf-3e1d-4c8a-b02d-ae365293e0c6", "name": "PT Contoh", "brandName": null},
        "hierarchicalJobCategory": {
            "name": "Taxi Driver",
            "level": 3,
            "parents": [
                {"name": "Supply Chain, Logistics & Transportation", "level": 1},
                {"name": "Transportation", "level": 2}
            ]
        },
        "jobSource": "EMPLOYER",
        "source": "NATIVE",
        "externalApplyURL": null
    })
}

#[test]
fn a_glints_job_says_where_it_is_and_who_may_apply() {
    let cases = [
        (
            "ONSITE",
            Workplace::Onsite,
            Some("Jakarta Selatan"),
            Elsewhere::Excluded,
            Scope::Onsite,
        ),
        (
            "HYBRID",
            Workplace::Hybrid,
            Some("Jakarta Selatan"),
            Elsewhere::Excluded,
            Scope::Hybrid,
        ),
        (
            "REMOTE",
            Workplace::Remote,
            None,
            Elsewhere::Excluded,
            Scope::Countries,
        ),
    ];
    for (kind, workplace, onsite_city, elsewhere, scope) in cases {
        let mut input = raw();
        input["workArrangementOption"] = json!(kind);
        input["isRemote"] = json!(kind == "REMOTE");
        if kind == "REMOTE" {
            input.as_object_mut().unwrap().remove("location");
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
        assert!(
            e.evidence
                .as_deref()
                .unwrap()
                .contains("workArrangementOption")
        );
    }
    let mut foreign = raw();
    foreign["workArrangementOption"] = json!("REMOTE");
    foreign["isRemote"] = json!(true);
    foreign["acceptsForeignApplications"] = json!(true);
    foreign.as_object_mut().unwrap().remove("location");
    let e = transform(foreign).unwrap().eligibility;
    assert_eq!(e.workplace, Workplace::Remote);
    assert_eq!(e.elsewhere, Elsewhere::Open);
    assert_eq!(e.confidence, 0.9);

    let mut province_only = raw();
    province_only["location"] = json!({
        "name": "DKI Jakarta",
        "formattedName": "DKI Jakarta",
        "level": 2,
        "countryCode": "ID",
        "parents": [{"name": "Indonesia", "formattedName": "Indonesia", "level": 1}]
    });
    assert_eq!(
        transform(province_only)
            .unwrap()
            .eligibility
            .onsite_city
            .as_deref(),
        Some("DKI Jakarta")
    );

    let mut missing = raw();
    missing
        .as_object_mut()
        .unwrap()
        .remove("workArrangementOption");
    let e = transform(missing).unwrap().eligibility;
    assert_eq!(e.workplace, Workplace::Unknown);
    assert_eq!(e.scope(), Scope::Unknown);
    assert_eq!(e.confidence, 0.5);
    assert!(e.onsite_city.is_none());
}

#[test]
fn glints_pay_uses_the_basic_range_and_only_when_published() {
    let job = transform(raw()).unwrap();
    let pay = job.pay.unwrap();
    assert_eq!(pay.base.len(), 1);
    let base = &pay.base[0];
    assert_eq!(base.currency, "IDR");
    assert_eq!(base.period, Some(Period::Month));
    assert_eq!(base.min, Some(5_000_000.0));
    assert_eq!(base.max, Some(6_000_000.0));
    let mut hidden = raw();
    hidden["shouldShowSalary"] = json!(false);
    assert!(transform(hidden).unwrap().pay.is_none());
    let mut missing = raw();
    missing.as_object_mut().unwrap().remove("salaries");
    assert!(transform(missing).unwrap().pay.is_none());
}

#[test]
fn glints_description_reads_draft_blocks_as_markdown() {
    let md = transform(raw()).unwrap().description_md.unwrap();
    for part in ["## Requirements", "- Drive safely", "Build things."] {
        assert!(md.contains(part), "{part}: {md}");
    }
    for empty_desc in ["null", "{}", "{\"entityMap\":{}}"] {
        let mut empty = raw();
        empty["descriptionJsonString"] = json!(empty_desc);
        assert!(
            transform(empty).unwrap().description_md.is_none(),
            "{empty_desc}"
        );
    }
}

#[test]
fn glints_maps_employment_types_categories_dates_and_urls() {
    let types = [
        ("FULL_TIME", "full_time"),
        ("PART_TIME", "part_time"),
        ("CONTRACT", "contract"),
        ("INTERNSHIP", "internship"),
        ("PROJECT_BASED", "project_based"),
    ];
    for (kind, expected) in types {
        let mut input = raw();
        input["type"] = json!(kind);
        assert_eq!(
            transform(input).unwrap().employment_type.as_deref(),
            Some(expected),
            "{kind}"
        );
    }
    let mut none = raw();
    none["type"] = Value::Null;
    assert!(transform(none).unwrap().employment_type.is_none());

    let job = transform(raw()).unwrap();
    assert_eq!(job.source_id, "glints");
    assert_eq!(job.source_job_id, "c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f");
    assert_eq!(job.title, "Driver");
    assert_eq!(job.company, "PT Contoh");
    assert!(job.seniority.is_none());
    assert_eq!(
        job.category.as_deref(),
        Some("Supply Chain, Logistics & Transportation; Transportation; Taxi Driver")
    );
    assert_eq!(
        job.canonical_url,
        "https://glints.com/id/opportunities/jobs/c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f"
    );
    assert_eq!(job.source_url, job.canonical_url);
    assert_eq!(job.apply_url.as_deref(), Some(job.canonical_url.as_str()));
    assert_eq!(
        job.posted_at.unwrap().to_rfc3339(),
        "2026-12-17T02:13:54.139483+00:00"
    );
    assert_eq!(
        job.expires_at.unwrap().to_rfc3339(),
        "2027-01-17T23:59:59+00:00"
    );
    assert_eq!(job.tech_tags, vec!["Delivery", "Driving"]);
    let experience = job.experience.unwrap();
    assert_eq!(experience.min_years, 1);
    assert_eq!(experience.max_years, Some(3));
    assert_eq!(experience.method, ExperienceMethod::Source);
    assert!(job.visa.is_none());

    let mut external = raw();
    external["externalApplyURL"] = json!("https://careers.example/apply/1");
    external["jobSource"] = json!("SOURCED");
    let job = transform(external).unwrap();
    assert_eq!(
        job.canonical_url,
        "https://glints.com/id/opportunities/s/c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f"
    );
    assert_eq!(
        job.apply_url.as_deref(),
        Some("https://careers.example/apply/1")
    );

    let mut messy = raw();
    messy["externalApplyURL"] = json!("not-a-url");
    messy["skills"] = json!([{"skill": null}, {"skill": {"name": "Go"}}]);
    messy["minYearsOfExperience"] = json!(2);
    messy["maxYearsOfExperience"] = json!(0);
    let job = transform(messy).unwrap();
    assert_eq!(job.apply_url.as_deref(), Some(job.canonical_url.as_str()));
    assert_eq!(job.tech_tags, vec!["Go"]);
    let exp = job.experience.unwrap();
    assert_eq!(exp.min_years, 2);
    assert_eq!(exp.max_years, None);

    let mut negative = raw();
    negative["minYearsOfExperience"] = json!(-1);
    assert!(transform(negative).unwrap().experience.is_none());

    let mut unbounded = raw();
    unbounded["minYearsOfExperience"] = json!(0);
    unbounded["maxYearsOfExperience"] = json!(50);
    let exp = transform(unbounded).unwrap().experience.unwrap();
    assert_eq!(exp.min_years, 0);
    assert_eq!(exp.max_years, None);
}

#[test]
fn glints_is_a_partial_indonesian_aggregator() {
    let source = Source::parse("glints").unwrap();
    assert_eq!(source.id(), "glints");
    assert_eq!(source.kind(), SourceKind::Aggregator);
    assert_eq!(source.host(), "glints.com");
    assert!(!source.remote_only());
    assert!(source.complete_id(&raw()).is_none());
    assert!(source.posting_country(&raw()).is_none());
}
