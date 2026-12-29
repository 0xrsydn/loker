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
        ("lokerid", false),
        ("dealls", false),
        ("glints", false),
        ("jsonld:nousresearch.com/careers", false),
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
    let reunion = serde_json::json!({
        "id": "1",
        "name": "Engineer",
        "location": { "city": "Saint-Denis", "country": "re", "fullLocation": "Saint-Denis, Saint-Denis" },
        "jobAd": { "sections": { "jobDescription": { "title": "", "text": "<p>Build.</p>" } } }
    });
    let job = loker_sources::job_from_raw(&sr, reunion, None, None).unwrap();
    assert_eq!(job.eligibility.countries, ["RE"]);
}

#[test]
fn adapters_only_store_real_iso_country_codes() {
    let cases: &[(&str, serde_json::Value, &[&str])] = &[
        (
            "lever:acme",
            serde_json::json!({
                "id": "l1", "text": "Eng", "hostedUrl": "https://jobs.lever.co/acme/l1",
                "workplaceType": "onsite", "country": "XX",
                "categories": { "location": "Unknownville" }
            }),
            &[],
        ),
        (
            "lever:acme",
            serde_json::json!({
                "id": "l2", "text": "Eng", "hostedUrl": "https://jobs.lever.co/acme/l2",
                "workplaceType": "onsite", "country": "EU",
                "categories": { "location": "Unknownville" }
            }),
            &[],
        ),
        (
            "lever:acme",
            serde_json::json!({
                "id": "l3", "text": "Eng", "hostedUrl": "https://jobs.lever.co/acme/l3",
                "workplaceType": "onsite", "country": "uk",
                "categories": { "location": "Unknownville" }
            }),
            &["GB"],
        ),
        (
            "recruitee:acme",
            serde_json::json!({
                "id": 10, "title": "Eng", "country_code": "EU", "on_site": true,
                "locations": [{ "city": "Unknownville", "country_code": "XX" }],
                "description": "<p>Build.</p>"
            }),
            &[],
        ),
        (
            "recruitee:acme",
            serde_json::json!({
                "id": 11, "title": "Eng", "country_code": "uk", "on_site": true,
                "locations": [{ "city": "Unknownville", "country_code": "UK" }],
                "description": "<p>Build.</p>"
            }),
            &["GB"],
        ),
        (
            "smartrecruiters:acme",
            serde_json::json!({
                "id": "s1", "name": "Eng",
                "location": { "city": "Unknownville", "country": "XX", "fullLocation": "Unknownville" },
                "jobAd": { "sections": { "jobDescription": { "title": "", "text": "<p>Build.</p>" } } }
            }),
            &[],
        ),
        (
            "smartrecruiters:acme",
            serde_json::json!({
                "id": "s2", "name": "Eng",
                "location": { "city": "Unknownville", "country": "EU", "fullLocation": "Unknownville" },
                "jobAd": { "sections": { "jobDescription": { "title": "", "text": "<p>Build.</p>" } } }
            }),
            &[],
        ),
        (
            "workable:acme",
            serde_json::json!({
                "shortcode": "W1", "title": "Eng", "url": "https://apply.workable.com/j/W1",
                "telecommuting": false,
                "locations": [{ "city": "Unknownville", "countryCode": "XX" }],
                "description": "<p>Build.</p>"
            }),
            &[],
        ),
        (
            "workable:acme",
            serde_json::json!({
                "shortcode": "W2", "title": "Eng", "url": "https://apply.workable.com/j/W2",
                "telecommuting": false,
                "locations": [{ "city": "Unknownville", "countryCode": "EU" }],
                "description": "<p>Build.</p>"
            }),
            &[],
        ),
        (
            "workable:acme",
            serde_json::json!({
                "shortcode": "W3", "title": "Eng", "url": "https://apply.workable.com/j/W3",
                "telecommuting": false,
                "locations": [{ "city": "Unknownville", "countryCode": "UK" }],
                "description": "<p>Build.</p>"
            }),
            &["GB"],
        ),
        (
            "breezy:acme",
            serde_json::json!({
                "id": "b1", "name": "Eng", "company": { "name": "Acme" },
                "location": { "city": "Unknownville", "country": { "id": "XX" }, "is_remote": false },
                "_description_html": "<p>Build.</p>"
            }),
            &[],
        ),
        (
            "breezy:acme",
            serde_json::json!({
                "id": "b2", "name": "Eng", "company": { "name": "Acme" },
                "location": { "city": "Unknownville", "country": { "id": "EU" }, "is_remote": false },
                "_description_html": "<p>Build.</p>"
            }),
            &[],
        ),
        (
            "breezy:acme",
            serde_json::json!({
                "id": "b3", "name": "Eng", "company": { "name": "Acme" },
                "location": { "city": "Unknownville", "country": { "id": "uk" }, "is_remote": false },
                "_description_html": "<p>Build.</p>"
            }),
            &["GB"],
        ),
        (
            "workable",
            serde_json::json!({
                "id": "w4", "url": "https://jobs.workable.com/view/w4/eng", "title": "Eng",
                "company": { "title": "Acme" }, "workplace": "remote",
                "locations": ["TELECOMMUTE"], "location": { "countryCode": "XX" },
                "description": "<p>Build.</p>"
            }),
            &[],
        ),
        (
            "workable",
            serde_json::json!({
                "id": "w5", "url": "https://jobs.workable.com/view/w5/eng", "title": "Eng",
                "company": { "title": "Acme" }, "workplace": "remote",
                "locations": ["TELECOMMUTE"], "location": { "countryCode": "EU" },
                "description": "<p>Build.</p>"
            }),
            &[],
        ),
    ];
    for (src_id, raw, want) in cases {
        let src = Source::parse(src_id).unwrap();
        let job = loker_sources::job_from_raw(&src, raw.clone(), None, None).unwrap();
        assert_eq!(job.eligibility.countries, *want, "{src_id} {raw}");
    }
}

#[test]
fn adapters_never_store_non_iso_country_codes() {
    use ephyra::prelude::*;
    use isocountry::CountryCode;
    const CODES: &[&str] = &[
        "", "XX", "EU", "ZZ", "XK", "uk", "UK", "us", "US", "DE", "fr", "12", "USA", "NA",
    ];
    const PLACES: &[&str] = &[
        "",
        "Remote",
        "Unknownville",
        "Berlin, Deutschland",
        "Atlanta, Georgia, United States",
        "Kinshasa, Congo (Democratic Republic of the)",
        "Anywhere in France, Belgium, Spain",
        "London, Ontario, Canada",
    ];
    const DESCS: &[&str] = &[
        "<p>Build things.</p>",
        "<p>Location: Malaysia preferred.</p>",
        "<p>Based in APAC timezones.</p>",
        "<p>Must be based in the Chicago, IL metro area.</p>",
    ];
    let make = |g: &mut Source| {
        let adapter = g.int(0..8u8);
        let code = if g.bool_with(0.8) {
            CODES[g.int(0..CODES.len())].to_string()
        } else {
            let a = (b'A' + g.int(0..26u8)) as char;
            let b = (b'A' + g.int(0..26u8)) as char;
            format!("{a}{b}")
        };
        let place = PLACES[g.int(0..PLACES.len())];
        let desc = DESCS[g.int(0..DESCS.len())];
        let remote = g.bool();
        (adapter, code, place, desc, remote)
    };
    check(
        &Config::default().tests(400),
        make,
        |(adapter, code, place, desc, remote)| {
            let (src_id, raw) = match adapter {
                0 => (
                    "lever:acme",
                    serde_json::json!({
                        "id": "1", "text": "Eng", "hostedUrl": "https://jobs.lever.co/acme/1",
                        "workplaceType": if remote { "remote" } else { "onsite" },
                        "country": code, "categories": { "location": place }, "description": desc
                    }),
                ),
                1 => (
                    "recruitee:acme",
                    serde_json::json!({
                        "id": 1, "title": "Eng", "country_code": code,
                        "remote": remote, "on_site": !remote,
                        "locations": [{ "city": place, "country_code": code }],
                        "description": desc
                    }),
                ),
                2 => (
                    "smartrecruiters:acme",
                    serde_json::json!({
                        "id": "1", "name": "Eng",
                        "location": { "city": place, "country": code, "fullLocation": place, "remote": remote },
                        "jobAd": { "sections": { "jobDescription": { "title": "", "text": desc } } }
                    }),
                ),
                3 => (
                    "workable:acme",
                    serde_json::json!({
                        "shortcode": "W1", "title": "Eng", "url": "https://apply.workable.com/j/W1",
                        "telecommuting": remote,
                        "locations": [{ "city": place, "countryCode": code }],
                        "description": desc
                    }),
                ),
                4 => (
                    "workable",
                    serde_json::json!({
                        "id": "w1", "url": "https://jobs.workable.com/view/w1/eng", "title": "Eng",
                        "company": { "title": "Acme" },
                        "workplace": if remote { "remote" } else { "on_site" },
                        "locations": if place.is_empty() { vec!["TELECOMMUTE"] } else { vec![place] },
                        "location": { "countryCode": code },
                        "description": desc
                    }),
                ),
                5 => (
                    "ashby:acme",
                    serde_json::json!({
                        "id": "a1", "title": "Eng", "jobUrl": "https://jobs.ashbyhq.com/acme/a1",
                        "location": place, "isRemote": remote,
                        "address": { "postalAddress": { "addressCountry": code } },
                        "descriptionHtml": desc
                    }),
                ),
                6 => (
                    "greenhouse:acme",
                    serde_json::json!({
                        "id": 1, "title": "Eng", "location": { "name": place },
                        "offices": [{ "name": place, "location": code }],
                        "content": desc
                    }),
                ),
                _ => (
                    "breezy:acme",
                    serde_json::json!({
                        "id": "b1", "name": "Eng", "company": { "name": "Acme" },
                        "location": {
                            "city": place,
                            "country": { "id": code },
                            "is_remote": remote,
                            "remote_details": if remote { serde_json::json!({ "value": "remote-location" }) } else { serde_json::Value::Null }
                        },
                        "_description_html": desc
                    }),
                ),
            };
            let src = loker_sources::Source::parse(src_id).unwrap();
            let job = loker_sources::job_from_raw(&src, raw, None, None).unwrap();
            job.eligibility
                .countries
                .iter()
                .all(|c| c.len() == 2 && c == &c.to_uppercase() && CountryCode::for_alpha2(c).is_ok())
        },
    )
    .assert_passed();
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
