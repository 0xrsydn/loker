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
        ("recruitee:acme", false),
        ("smartrecruiters:acme", false),
        ("workable:acme", false),
        ("lokerid", false),
        ("dealls", false),
        ("glints", false),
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
    use loker_core::model::Elsewhere;
    let lever = Source::parse("lever:acme").unwrap();
    let cases = [
        (
            "Massachusetts - Boston",
            "US",
            "countries",
            Elsewhere::Excluded,
        ),
        ("Bayou Territory", "US", "countries", Elsewhere::Excluded),
        ("Remote", "US", "countries", Elsewhere::NotStated),
        ("Bogota", "CO", "unknown", Elsewhere::Excluded),
        ("Anywhere", "US", "worldwide", Elsewhere::Open),
    ];
    for (location, country, scope, elsewhere) in cases {
        let raw = serde_json::json!({
            "id": "1", "text": "Engineer", "workplaceType": "remote", "country": country,
            "categories": { "location": location, "allLocations": [location] },
            "hostedUrl": "https://jobs.lever.co/acme/1", "description": "<p>Build.</p>"
        });
        let job = loker_sources::job_from_raw(&lever, raw, None, None).unwrap();
        let wire = serde_json::to_value(&job.eligibility).unwrap();
        assert_eq!(wire["scope"], scope, "{location}: {wire}");
        assert_eq!(job.eligibility.elsewhere, elsewhere, "{location}: {wire}");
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
fn ashby_reads_postal_addresses_without_turning_a_remote_address_into_a_limit() {
    use loker_core::model::{Elsewhere, Workplace};
    let ashby = Source::parse("ashby:acme").unwrap();

    let harvey = serde_json::json!({
        "id": "1",
        "title": "Engineer",
        "location": "Remote",
        "workplaceType": "Remote",
        "address": { "postalAddress": { "addressCountry": "United States" } },
        "jobUrl": "https://jobs.ashbyhq.com/acme/1",
        "descriptionHtml": "<p>Build things.</p>"
    });
    let job = loker_sources::job_from_raw(&ashby, harvey, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.countries, ["US"]);
    assert_eq!(job.eligibility.elsewhere, Elsewhere::NotStated);

    let desc_wins = serde_json::json!({
        "id": "2",
        "title": "SDR - Australia",
        "location": "Remote",
        "workplaceType": "Remote",
        "address": { "postalAddress": { "addressLocality": "San Francisco", "addressCountry": "United States" } },
        "jobUrl": "https://jobs.ashbyhq.com/acme/2",
        "descriptionHtml": "<p>Work remotely in Australia.</p>"
    });
    let job = loker_sources::job_from_raw(&ashby, desc_wins, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.countries, ["AU"]);
    assert_eq!(job.eligibility.elsewhere, Elsewhere::Excluded);

    let nooks = serde_json::json!({
        "id": "3",
        "title": "Support Engineer",
        "location": "Pacific Time Zone",
        "workplaceType": "Remote",
        "address": { "postalAddress": { "addressCountry": "United States" } },
        "jobUrl": "https://jobs.ashbyhq.com/acme/3",
        "descriptionHtml": "<p>Support customers.</p>"
    });
    let job = loker_sources::job_from_raw(&ashby, nooks, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.countries, ["US"]);
    assert_eq!(job.eligibility.elsewhere, Elsewhere::Excluded);

    let hybrid_sec = serde_json::json!({
        "id": "4",
        "title": "Engineer",
        "location": "SF Office",
        "workplaceType": "Hybrid",
        "address": { "postalAddress": { "addressLocality": "San Francisco", "addressCountry": "USA" } },
        "secondaryLocations": [
            { "location": "Espoo", "address": { "postalAddress": { "addressLocality": "Espoo", "addressCountry": "Finland" } } }
        ],
        "jobUrl": "https://jobs.ashbyhq.com/acme/4",
        "descriptionHtml": "<p>Hybrid role.</p>"
    });
    let job = loker_sources::job_from_raw(&ashby, hybrid_sec, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Hybrid);
    assert_eq!(job.eligibility.countries, ["FI", "US"]);
}

#[test]
fn greenhouse_reads_metadata_and_offices_without_turning_an_hq_into_a_limit() {
    use loker_core::model::{Elsewhere, Workplace};
    let gh = Source::parse("greenhouse:acme").unwrap();

    let cloudflare_hybrid = serde_json::json!({
        "id": 1,
        "title": "Engineer",
        "location": { "name": "Hybrid" },
        "offices": [{ "name": "Austin, TX", "location": "Austin, TX, United States" }],
        "metadata": [{ "name": "Job Posting Location", "value": ["Austin, TX"] }],
        "content": "<p>Build.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, cloudflare_hybrid, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Hybrid);
    assert_eq!(job.eligibility.countries, ["US"]);
    assert_eq!(job.eligibility.onsite_city.as_deref(), Some("Austin, TX"));

    let cloudflare_dist = serde_json::json!({
        "id": 2,
        "title": "Account Executive",
        "location": { "name": "Distributed" },
        "offices": [{ "name": "United States" }],
        "metadata": [{ "name": "Job Posting Location", "value": ["Madison, WI"] }],
        "content": "<p>Sell.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, cloudflare_dist, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.countries, ["US"]);

    let stripe_na = serde_json::json!({
        "id": 3,
        "title": "Engineering Manager",
        "location": { "name": "N/A" },
        "offices": [{ "name": "US" }],
        "content": "<p>Manage.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, stripe_na, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Unknown);
    assert_eq!(job.eligibility.countries, ["US"]);

    let ondo_remote = serde_json::json!({
        "id": 4,
        "title": "Designer",
        "location": { "name": "Remote" },
        "offices": [{ "name": "Remote (US)" }],
        "content": "<p>Design.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, ondo_remote, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.countries, ["US"]);
    assert_eq!(job.eligibility.elsewhere, Elsewhere::Excluded);

    let remote_hq = serde_json::json!({
        "id": 5,
        "title": "Mission Engineer - Vancouver, British Columbia",
        "location": { "name": "Remote" },
        "offices": [{ "name": "Scottsdale, AZ", "location": "Scottsdale, Arizona, United States" }],
        "content": "<p>Build things.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, remote_hq, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert!(job.eligibility.countries.is_empty());
    assert!(job.eligibility.regions.is_empty());

    let remote_province_office = serde_json::json!({
        "id": 9,
        "title": "Software Engineer",
        "location": { "name": "Remote" },
        "offices": [{ "name": "NL" }],
        "content": "<p>Build things.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, remote_province_office, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert!(job.eligibility.countries.is_empty());
    assert!(job.eligibility.regions.is_empty());

    let chieti = serde_json::json!({
        "id": 6,
        "title": "Agente",
        "location": { "name": "Chieti" },
        "offices": [{ "name": "Chieti" }, { "name": "Fermo, FM, Italy" }],
        "content": "<p>Vendite.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, chieti, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Unknown);
    assert_eq!(job.eligibility.countries, ["IT"]);

    let meta_wp = serde_json::json!({
        "id": 7,
        "title": "Engineer",
        "location": { "name": "London, United Kingdom" },
        "metadata": [{ "name": "Workplace Type", "value": "Hybrid" }],
        "content": "<p>Build.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, meta_wp, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Hybrid);
    assert_eq!(job.eligibility.countries, ["GB"]);

    let null_fields = serde_json::json!({
        "id": 8,
        "title": "Engineer",
        "location": { "name": "Berlin, Germany" },
        "offices": null,
        "metadata": null,
        "content": "<p>Build.</p>"
    });
    let job = loker_sources::job_from_raw(&gh, null_fields, None, None).unwrap();
    assert_eq!(job.eligibility.countries, ["DE"]);
}

#[test]
fn recruitee_and_smartrecruiters_fall_back_to_structured_country_codes() {
    use loker_core::model::Workplace;
    let rec = Source::parse("recruitee:acme").unwrap();
    let dutch = serde_json::json!({
        "id": 1,
        "title": "Monteur",
        "country_code": "NL",
        "on_site": true,
        "locations": [{ "city": "Maastricht", "country": "Nederland", "country_code": "NL" }],
        "description": "<p>Werk.</p>"
    });
    let job = loker_sources::job_from_raw(&rec, dutch, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Onsite);
    assert_eq!(job.eligibility.countries, ["NL"]);

    let mixed = serde_json::json!({
        "id": 2,
        "title": "Examinator",
        "country_code": "NL",
        "remote": true,
        "on_site": true,
        "locations": [{ "city": "Assen", "country": "Nederland", "country_code": "NL" }],
        "description": "<p>Werk.</p>"
    });
    let job = loker_sources::job_from_raw(&rec, mixed, None, None).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Unknown);
    assert_eq!(job.eligibility.countries, ["NL"]);

    let sr = Source::parse("smartrecruiters:acme").unwrap();
    let kosovo = serde_json::json!({
        "id": "1",
        "name": "Engineer",
        "location": { "city": "Pristina", "country": "xk", "fullLocation": "Pristina, Pristina, Kosovo" },
        "jobAd": { "sections": { "jobDescription": { "title": "", "text": "<p>Build.</p>" } } }
    });
    let job = loker_sources::job_from_raw(&sr, kosovo, None, None).unwrap();
    assert_eq!(job.eligibility.countries, ["XK"]);
}
