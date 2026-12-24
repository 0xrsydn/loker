use loker_core::board::{Ats, Board};
use loker_core::model::{Scope, Workplace};
use loker_sources::breezy::{extract_description_html, transform};
use serde_json::json;

#[test]
fn parses_breezy_board_urls_and_ignores_reserved_subdomains() {
    let cases = [
        ("https://tuner.breezy.hr/", Some("breezy:tuner")),
        (
            "https://Solen-Software-Group.breezy.hr/p/7500decb8902-ai-tech-lead",
            Some("breezy:solen-software-group"),
        ),
        ("https://tuyo.breezy.hr/json", Some("breezy:tuyo")),
        ("https://www.breezy.hr/pricing", None),
        ("https://breezy.hr/", None),
        ("https://app.breezy.hr/app/c/1", None),
        ("https://gallery-cdn.breezy.hr/abc/logo.png", None),
        ("https://a.b.breezy.hr/p/1", None),
    ];
    for (url, expected) in cases {
        let got = Board::from_url(url).map(|b| b.to_string());
        assert_eq!(got.as_deref(), expected, "{url}");
    }
    assert_eq!(
        Board::new(Ats::Breezy, "Tuner").unwrap().key(),
        "breezy:tuner"
    );
}

#[test]
fn extracts_description_html_across_nested_divs() {
    let html = r#"
      <div class="container position-description">
        <div class="sidebar">Apply</div>
        <div class="description">
          <h2>About Tuner</h2>
          <div class="inner"><p>Build voice AI.</p></div>
        </div>
      </div>
    "#;
    let desc = extract_description_html(html).expect("description found");
    assert!(desc.contains("<h2>About Tuner</h2>"));
    assert!(desc.contains("<div class=\"inner\"><p>Build voice AI.</p></div>"));
    assert!(!desc.contains("sidebar"));
}

#[test]
fn transforms_remote_any_remote_location_hybrid_and_onsite_positions() {
    let worldwide = json!({
        "id": "d2b637ebe426",
        "name": "Founding Engineer",
        "url": "https://tuyo.breezy.hr/p/d2b637ebe426-founding-engineer",
        "published_date": "2026-11-17T15:18:20.258Z",
        "type": { "id": "fullTime", "name": "Full-Time" },
        "department": "Engineering",
        "salary": "$140,000 – $180,000 / year",
        "company": {
            "name": "Tuyo",
            "logo_url": "https://gallery-cdn.breezy.hr/1651/logo.png"
        },
        "location": {
            "country": { "name": "United States", "id": "US" },
            "city": "Miami",
            "is_remote": true,
            "remote_details": { "value": "remote" }
        },
        "_description_html": "<p>Build sovereign money.</p>"
    });
    let job = transform("breezy:tuyo", "tuyo", worldwide).unwrap();
    assert_eq!(job.company, "Tuyo");
    assert_eq!(
        job.company_logo.as_deref(),
        Some("https://gallery-cdn.breezy.hr/1651/logo.png")
    );
    assert_eq!(
        job.apply_url.as_deref(),
        Some("https://tuyo.breezy.hr/p/d2b637ebe426-founding-engineer/apply")
    );
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.scope(), Scope::Worldwide);
    assert!(job.pay.is_some());
    assert!(
        job.description_md
            .as_deref()
            .unwrap()
            .contains("Build sovereign money.")
    );

    let remote_loc = json!({
        "id": "54bcc7f5fa1801",
        "name": "Senior Software Engineer",
        "url": "https://tuner.breezy.hr/p/54bcc7f5fa1801-senior-software-engineer",
        "published_date": "2026-11-24T16:53:57.398Z",
        "company": { "name": "Tuner" },
        "location": {
            "country": { "name": "Egypt", "id": "EG" },
            "city": "ANY",
            "is_remote": true,
            "remote_details": { "value": "remote-location" },
            "name": "ANY, EG"
        }
    });
    let job = transform("breezy:tuner", "tuner", remote_loc).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.scope(), Scope::Countries);
    assert_eq!(job.eligibility.countries, vec!["EG"]);

    let hybrid = json!({
        "id": "7500decb8902",
        "name": "AI Tech Lead",
        "company": { "name": "Solen" },
        "location": {
            "country": { "name": "Brazil", "id": "BR" },
            "city": "São Paulo",
            "is_remote": true,
            "remote_details": { "value": "hybrid" }
        }
    });
    let job = transform("breezy:solen", "solen", hybrid).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Hybrid);
    assert_eq!(job.eligibility.countries, vec!["BR"]);

    let onsite = json!({
        "id": "abc123",
        "name": "Office Manager",
        "company": { "name": "Solen" },
        "location": {
            "country": { "name": "Canada", "id": "CA" },
            "is_remote": false,
            "remote_details": null
        }
    });
    let job = transform("breezy:solen", "solen", onsite).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Onsite);
    assert_eq!(job.eligibility.countries, vec!["CA"]);
}

#[test]
fn breezy_structured_country_codes_fill_localized_names_and_reject_invalid_codes() {
    let localized = json!({
        "id": "loc1",
        "name": "Account Manager",
        "company": { "name": "Solen" },
        "locations": [
            { "city": "Brno", "country": { "name": "Česko", "id": "CZ" }, "is_remote": false },
            { "city": "Utrecht", "country": { "name": "Nederland", "id": "NL" }, "is_remote": false }
        ]
    });
    let job = transform("breezy:solen", "solen", localized).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Onsite);
    assert_eq!(job.eligibility.countries, vec!["CZ", "NL"]);

    let remote_loc = json!({
        "id": "loc2",
        "name": "Engineer",
        "company": { "name": "Solen" },
        "location": {
            "city": "ANY",
            "country": { "name": "Česko", "id": "CZ" },
            "is_remote": true,
            "remote_details": { "value": "remote-location" }
        },
        "_description_html": "<p>Build things.</p>"
    });
    let job = transform("breezy:solen", "solen", remote_loc).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.countries, vec!["CZ"]);

    let invalid = json!({
        "id": "loc3",
        "name": "Engineer",
        "company": { "name": "Solen" },
        "location": {
            "city": "Unknownville",
            "country": { "id": "XX" },
            "is_remote": false
        }
    });
    let job = transform("breezy:solen", "solen", invalid).unwrap();
    assert!(job.eligibility.countries.is_empty());

    let uk = json!({
        "id": "loc4",
        "name": "Engineer",
        "company": { "name": "Solen" },
        "location": {
            "city": "Unknownville",
            "country": { "id": "uk" },
            "is_remote": false
        }
    });
    let job = transform("breezy:solen", "solen", uk).unwrap();
    assert_eq!(job.eligibility.countries, vec!["GB"]);
}
