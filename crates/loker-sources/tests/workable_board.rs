use loker_core::model::{Scope, Workplace};
use loker_sources::Source;
use loker_sources::workable_board::{one_per_shortcode, transform};
use serde_json::{Value, json};

fn jobs() -> Vec<Value> {
    let board = json!({
        "name": "Hugging Face",
        "description": "We are on a journey to democratize good AI.",
        "jobs": [
            {
                "title": "Open-Source Machine Learning Engineer - EMEA Remote",
                "shortcode": "81B46579FE",
                "code": "",
                "employment_type": "Full-time",
                "telecommuting": true,
                "department": "Open Source",
                "url": "https://apply.workable.com/j/81B46579FE",
                "shortlink": "https://apply.workable.com/j/81B46579FE",
                "application_url": "https://apply.workable.com/j/81B46579FE/apply",
                "published_on": "2026-05-29",
                "created_at": "2026-05-29",
                "country": "France",
                "city": "Paris",
                "state": "Île-de-France",
                "education": "",
                "experience": "",
                "function": "Engineering",
                "industry": "Computer Software",
                "locations": [
                    {
                        "country": "France",
                        "countryCode": "FR",
                        "city": "Paris",
                        "region": "Île-de-France",
                        "hidden": false
                    }
                ],
                "description": "<p>At Hugging Face, we're on a journey to democratize good AI.</p><h3>About the Role</h3><p>You'll work on open-source libraries such as Transformers and Datasets.</p><ul><li>Python</li><li>PyTorch</li></ul>"
            },
            {
                "title": "Open-Source Machine Learning Engineer - US Remote",
                "shortcode": "19A136F8E2",
                "code": "",
                "employment_type": "Full-time",
                "telecommuting": true,
                "department": "Open Source",
                "url": "https://apply.workable.com/j/19A136F8E2",
                "shortlink": "https://apply.workable.com/j/19A136F8E2",
                "application_url": "https://apply.workable.com/j/19A136F8E2/apply",
                "published_on": "2026-05-29",
                "created_at": "2026-05-29",
                "country": "United States",
                "city": "New York",
                "state": "New York",
                "education": "",
                "experience": "",
                "function": "Engineering",
                "industry": "Computer Software",
                "locations": [
                    {
                        "country": "United States",
                        "countryCode": "US",
                        "city": "New York",
                        "region": "New York",
                        "hidden": false
                    }
                ],
                "description": "<p>Improve the open-source machine learning ecosystem from the United States.</p>"
            },
            {
                "title": "Wild Card (Austin)",
                "shortcode": "0BD8C06DB3",
                "code": "",
                "employment_type": "Part-time",
                "telecommuting": false,
                "department": "Wild Card",
                "url": "https://apply.workable.com/j/0BD8C06DB3",
                "shortlink": "https://apply.workable.com/j/0BD8C06DB3",
                "application_url": "https://apply.workable.com/j/0BD8C06DB3/apply",
                "published_on": "2024-10-17",
                "created_at": "2022-10-19",
                "country": "United States",
                "city": "Austin",
                "state": "Texas",
                "education": "Unspecified",
                "experience": "",
                "function": "",
                "industry": "Computer Software",
                "locations": [
                    {
                        "country": "United States",
                        "countryCode": "US",
                        "city": "Austin",
                        "region": "Texas",
                        "hidden": false
                    }
                ],
                "description": "<p>Tell us how you would make an impact.</p>"
            }
        ]
    });
    let company = board["name"].clone();
    board["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .cloned()
        .map(|mut job| {
            job["company_name"] = company.clone();
            job
        })
        .collect()
}

#[test]
fn a_workable_board_job_says_where_it_is_and_who_may_apply() {
    let jobs: Vec<_> = jobs()
        .into_iter()
        .map(|raw| transform("workable:huggingface", "huggingface", raw).unwrap())
        .collect();

    let remote = &jobs[0];
    assert_eq!(remote.source_job_id, "81B46579FE");
    assert_eq!(remote.company, "Hugging Face");
    assert_eq!(
        remote.canonical_url,
        "https://apply.workable.com/j/81B46579FE"
    );
    assert_eq!(
        remote.apply_url.as_deref(),
        Some("https://apply.workable.com/j/81B46579FE/apply")
    );
    assert_eq!(remote.category.as_deref(), Some("Open Source; Engineering"));
    assert_eq!(remote.employment_type.as_deref(), Some("full_time"));
    assert_eq!(
        remote.posted_at.unwrap().to_rfc3339(),
        "2026-05-29T00:00:00+00:00"
    );
    assert!(
        remote
            .description_md
            .as_deref()
            .unwrap()
            .contains("About the Role")
    );
    assert_eq!(remote.eligibility.workplace, Workplace::Remote);
    assert_eq!(remote.eligibility.countries, vec!["FR".to_string()]);

    assert_eq!(jobs[1].eligibility.countries, vec!["US".to_string()]);

    let onsite = &jobs[2];
    assert_eq!(onsite.eligibility.scope(), Scope::Onsite);
    assert_eq!(onsite.eligibility.countries, vec!["US".to_string()]);
    assert_eq!(onsite.employment_type.as_deref(), Some("part_time"));
    assert_eq!(
        onsite.posted_at.unwrap().to_rfc3339(),
        "2022-10-19T00:00:00+00:00",
        "created_at wins over a later published_on"
    );
}

#[test]
fn workable_board_falls_back_to_published_on_without_created_at() {
    for created_at in [None, Some("")] {
        let mut raw = jobs().remove(2);
        match created_at {
            None => {
                raw.as_object_mut().unwrap().remove("created_at");
            }
            Some(v) => {
                raw["created_at"] = json!(v);
            }
        }
        let job = transform("workable:huggingface", "huggingface", raw).unwrap();
        assert_eq!(
            job.posted_at.unwrap().to_rfc3339(),
            "2024-10-17T00:00:00+00:00",
            "created_at={created_at:?}"
        );
    }
}

#[test]
fn a_job_on_workables_hybrid_list_is_hybrid_where_it_is() {
    let mut marked = jobs().remove(2);
    marked["workplace"] = json!("hybrid");
    let job = transform("workable:huggingface", "huggingface", marked).unwrap();
    assert_eq!(job.eligibility.scope(), Scope::Hybrid);
    assert_eq!(job.eligibility.countries, vec!["US".to_string()]);
}

#[test]
fn without_the_board_name_the_account_names_the_company() {
    let mut raw = jobs().remove(0);
    raw.as_object_mut().unwrap().remove("company_name");
    let job = transform("workable:huggingface", "huggingface", raw).unwrap();
    assert_eq!(job.company, "huggingface");
}

#[test]
fn a_job_listed_once_per_city_is_one_job_in_every_city() {
    let at = |city: &str| json!([{ "country": "United States", "countryCode": "US", "city": city, "region": "California" }]);
    let listed = vec![
        json!({ "shortcode": "66A39FE402", "title": "Nurse", "city": "Placerville", "locations": at("Placerville") }),
        json!({ "shortcode": "0EFB686FC4", "title": "Aide", "city": "Folsom", "locations": at("Folsom") }),
        json!({ "shortcode": "66A39FE402", "title": "Nurse", "city": "Diamond Springs", "locations": at("Diamond Springs") }),
        json!({ "shortcode": "66A39FE402", "title": "Nurse", "city": "Placerville", "locations": at("Placerville") }),
    ];
    let jobs = one_per_shortcode(listed);
    let cities: Vec<(&str, Vec<&str>)> = jobs
        .iter()
        .map(|j| {
            (
                j["shortcode"].as_str().unwrap(),
                j["locations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l["city"].as_str().unwrap())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        cities,
        [
            ("66A39FE402", vec!["Placerville", "Diamond Springs"]),
            ("0EFB686FC4", vec!["Folsom"]),
        ]
    );
}

#[test]
fn only_an_experience_naming_one_level_is_a_seniority() {
    let cases = [
        ("Entry level", Some("entry level")),
        ("Internship", Some("internship")),
        ("Director", Some("director")),
        ("Executive", Some("executive")),
        ("Mid-Senior level", None),
        ("Associate", None),
        ("", None),
    ];
    for (experience, seniority) in cases {
        let mut raw = jobs().remove(0);
        raw["experience"] = json!(experience);
        let job = transform("workable:huggingface", "huggingface", raw).unwrap();
        assert_eq!(job.seniority.as_deref(), seniority, "{experience}");
    }
}

#[test]
fn the_posting_country_is_the_first_locations_code() {
    let source = Source::parse("workable:huggingface").unwrap();
    let cases = [
        (
            json!({ "locations": [{ "countryCode": "fr" }, { "countryCode": "US" }] }),
            Some("FR"),
        ),
        (json!({ "locations": [{ "countryCode": "" }] }), None),
        (json!({ "locations": [] }), None),
    ];
    for (raw, country) in cases {
        assert_eq!(source.posting_country(&raw).as_deref(), country, "{raw}");
    }
}

#[test]
fn locations_country_codes_fill_in_unparsed_or_additional_countries() {
    let mut onsite = jobs().remove(2);
    onsite["locations"] = json!([
        { "country": "Nederland", "countryCode": "NL", "city": "Utrecht", "region": "Utrecht" },
        { "country": "France", "countryCode": "FR", "city": "Paris", "region": "Île-de-France" }
    ]);
    let job = transform("workable:huggingface", "huggingface", onsite).unwrap();
    assert_eq!(job.eligibility.countries, ["FR", "NL"]);

    let mut remote_local = jobs().remove(0);
    remote_local["locations"] =
        json!([{ "country": "Nederland", "countryCode": "NL", "city": "Utrecht" }]);
    let job = transform("workable:huggingface", "huggingface", remote_local).unwrap();
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.countries, ["NL"]);

    let mut remote_desc = jobs().remove(0);
    remote_desc["locations"] =
        json!([{ "country": "Nederland", "countryCode": "NL", "city": "Utrecht" }]);
    remote_desc["description"] = json!("<p>Fully remote, based in Germany.</p>");
    let job = transform("workable:huggingface", "huggingface", remote_desc).unwrap();
    assert_eq!(job.eligibility.countries, ["DE"]);
}
