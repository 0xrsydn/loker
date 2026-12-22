use loker_sources::{SOURCES, Source};

#[test]
fn only_boards_that_list_nothing_but_remote_jobs_are_remote_only() {
    let cases = [
        ("himalayas", true),
        ("jobicy", true),
        ("remoteok", true),
        ("weworkremotely", true),
        ("workable", true),
        ("ycombinator", false),
        ("greenhouse:acme", false),
        ("ashby:acme", false),
        ("lever:acme", false),
        ("breezy:tuner", false),
        ("recruitee:acme", false),
        ("smartrecruiters:acme", false),
        ("workable:acme", false),
    ];
    assert_eq!(cases.len(), SOURCES.len(), "a row for every source");
    for (id, remote_only) in cases {
        assert_eq!(
            Source::parse(id).unwrap().remote_only(),
            remote_only,
            "{id}: a remote-only board lets its descriptions name places for unknown-workplace jobs"
        );
    }
}

#[test]
fn a_remote_lever_job_in_a_place_no_rule_reads_takes_lever_s_country() {
    let lever = Source::parse("lever:acme").unwrap();
    let cases = [
        ("Massachusetts - Boston", "US", "countries"),
        ("Remote", "US", "unknown"),
        ("Bogota", "CO", "unknown"),
        ("Anywhere", "US", "worldwide"),
    ];
    for (location, country, scope) in cases {
        let raw = serde_json::json!({
            "id": "1", "text": "Engineer", "workplaceType": "remote", "country": country,
            "categories": { "location": location, "allLocations": [location] },
            "hostedUrl": "https://jobs.lever.co/acme/1", "description": "<p>Build.</p>"
        });
        let job = loker_sources::job_from_raw(&lever, raw, None, None).unwrap();
        let wire = serde_json::to_value(&job.eligibility).unwrap();
        assert_eq!(wire["scope"], scope, "{location}: {wire}");
    }
}

#[test]
fn a_smartrecruiters_work_mode_field_wins_over_the_location_flags() {
    let sr = Source::parse("smartrecruiters:acme").unwrap();
    let cases = [
        (true, None, "remote"),
        (true, Some(("Home based?", "Hybrid")), "hybrid"),
        (true, Some(("Job Location", "On-Site Waltham")), "onsite"),
        (false, Some(("Remote Eligible", "Yes")), "remote"),
        (false, Some(("Work Model", "Onsite")), "onsite"),
        (false, Some(("Brands", "Hybrid Co")), "onsite"),
    ];
    for (remote, field, workplace) in cases {
        let custom: Vec<_> = field
            .map(|(l, v)| serde_json::json!({ "fieldLabel": l, "valueLabel": v }))
            .into_iter()
            .collect();
        let raw = serde_json::json!({
            "id": "1", "name": "Engineer", "customField": custom,
            "location": { "city": "Boston", "country": "us", "remote": remote, "hybrid": false,
                          "fullLocation": "Boston, MA, United States" },
            "jobAd": { "sections": { "jobDescription": { "title": "", "text": "<p>Build.</p>" } } }
        });
        let job = loker_sources::job_from_raw(&sr, raw, None, None).unwrap();
        let wire = serde_json::to_value(&job.eligibility).unwrap();
        assert_eq!(wire["workplace"], workplace, "{field:?}: {wire}");
    }
}

#[test]
fn a_feed_s_logo_is_read_where_it_keeps_it() {
    let wwr_img = "https://we-work-remotely.imgix.net/logos/0123/logo.gif?ixlib=rails-4.0.0&w=50&h=50&dpr=2&fit=fill&auto=compress";
    let wwr = |description: &str| {
        serde_json::json!({
            "link": "https://weworkremotely.com/remote-jobs/acme-dev", "title": "Acme: Dev",
            "region": "Anywhere in the World", "description": description
        })
    };
    let himalayas = |logo: &str| {
        serde_json::json!({
            "guid": "https://himalayas.app/companies/acme/jobs/dev", "title": "Dev",
            "companyName": "Acme", "companyLogo": logo
        })
    };
    let remoteok = |company_logo: &str, logo: &str| {
        serde_json::json!({
            "id": "7", "url": "https://remoteok.com/remote-jobs/7", "position": "Dev",
            "company": "Acme", "company_logo": company_logo, "logo": logo
        })
    };
    let cases = [
        (
            "himalayas",
            himalayas("https://cdn-images.himalayas.app/acme.png"),
            Some("https://cdn-images.himalayas.app/acme.png"),
        ),
        ("himalayas", himalayas(""), None),
        (
            "jobicy",
            serde_json::json!({
                "id": 1, "url": "https://jobicy.com/jobs/1-dev", "jobTitle": "Dev",
                "companyName": "Acme", "companyLogo": "https://jobicy.com/data/acme.webp"
            }),
            Some("https://jobicy.com/data/acme.webp"),
        ),
        ("remoteok", remoteok("", ""), None),
        (
            "remoteok",
            remoteok("", "https://remoteok.com/assets/acme.png"),
            Some("https://remoteok.com/assets/acme.png"),
        ),
        (
            "weworkremotely",
            wwr(&format!(
                "<img src=\"{}\" /><p>Build.</p>",
                wwr_img.replace('&', "&amp;")
            )),
            Some(wwr_img),
        ),
        (
            "weworkremotely",
            wwr("<p>Build.</p><img src=\"https://cdn.example/diagram.png\" />"),
            None,
        ),
        (
            "workable",
            serde_json::json!({
                "id": "j1", "url": "https://jobs.workable.com/view/abc/dev", "title": "Dev",
                "company": {
                    "title": "Acme",
                    "image": "https://workablehr.s3.amazonaws.com/uploads/account/logo/1/logo"
                }
            }),
            Some("https://workablehr.s3.amazonaws.com/uploads/account/logo/1/logo"),
        ),
        (
            "workable",
            serde_json::json!({
                "id": "j1", "url": "https://jobs.workable.com/view/abc/dev", "title": "Dev",
                "company": { "title": "Acme", "image": "http://insecure.example/logo" }
            }),
            None,
        ),
    ];
    for (source, raw, logo) in cases {
        let source = Source::parse(source).unwrap();
        let job = loker_sources::job_from_raw(&source, raw.clone(), None, None).unwrap();
        assert_eq!(job.company_logo.as_deref(), logo, "{raw}");
    }
}

#[test]
fn we_work_remotely_keeps_the_logo_in_its_description() {
    let raw = serde_json::json!({
        "link": "https://weworkremotely.com/remote-jobs/acme-dev", "title": "Acme: Dev",
        "region": "Anywhere in the World",
        "description": "<img src=\"https://we-work-remotely.imgix.net/logos/1/logo.gif?w=50&amp;h=50\" /><p>Build.</p>"
    });
    let source = Source::parse("weworkremotely").unwrap();
    let job = loker_sources::job_from_raw(&source, raw, None, None).unwrap();
    assert_eq!(
        job.description_md.as_deref(),
        Some("![](https://we-work-remotely.imgix.net/logos/1/logo.gif?w=50\\&h=50)\n\nBuild.")
    );
}

#[test]
fn recruitee_prefers_created_at_over_published_at() {
    let cases = [
        (
            Some("2026-09-01 08:30:00 UTC"),
            Some("2026-09-25 10:00:00 UTC"),
            Some("2026-09-01T08:30:00+00:00"),
        ),
        (
            Some(""),
            Some("2026-09-25 10:00:00 UTC"),
            Some("2026-09-25T10:00:00+00:00"),
        ),
        (
            None,
            Some("2026-09-25 10:00:00 UTC"),
            Some("2026-09-25T10:00:00+00:00"),
        ),
    ];
    for (created_at, published_at, want) in cases {
        let raw = serde_json::json!({
            "id": 42,
            "title": "Backend Engineer",
            "company_name": "Acme",
            "created_at": created_at,
            "published_at": published_at
        });
        let job = loker_sources::recruitee::transform("recruitee:acme", "acme", raw).unwrap();
        assert_eq!(
            job.posted_at.map(|t| t.to_rfc3339()).as_deref(),
            want,
            "created_at={created_at:?}, published_at={published_at:?}"
        );
    }
}
