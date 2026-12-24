use loker_core::model::{Elsewhere, Scope};
use loker_sources::workable::transform;
use serde_json::json;

#[test]
fn workplace_and_locations_say_who_may_apply() {
    let job = |workplace: &str, locations: Vec<&str>| {
        transform(json!({
            "id": "j1", "url": "https://jobs.workable.com/view/abc/dev", "title": "Developer",
            "company": {"title": "Acme"}, "workplace": workplace, "locations": locations,
            "location": {"countryName": "Philippines"},
            "description": "<p>Build things.</p>", "requirementsSection": "<p>Five years of Rust.</p>",
            "employmentType": "Full-time", "created": "2026-11-19T22:02:49.341Z"
        }))
        .unwrap()
    };
    let remote = job("remote", vec!["TELECOMMUTE", "Philippines"]);
    assert_eq!(
        (
            remote.eligibility.scope(),
            remote.eligibility.countries.clone()
        ),
        (Scope::Countries, vec!["PH".to_string()])
    );
    assert!(
        remote
            .description_md
            .unwrap()
            .contains("Five years of Rust")
    );
    let state = job(
        "remote",
        vec!["TELECOMMUTE", "Milwaukee, Wisconsin, United States"],
    );
    assert_eq!(state.eligibility.countries, vec!["US".to_string()]);
    assert_eq!(
        job("remote", vec!["TELECOMMUTE"]).eligibility.countries,
        vec!["PH".to_string()],
        "no place but the marker: the country Workable gives"
    );
    assert_eq!(
        job("hybrid", vec!["Makati City, Metro Manila, Philippines"])
            .eligibility
            .scope(),
        Scope::Hybrid
    );
    assert_eq!(
        job("on_site", vec!["Manila"]).eligibility.scope(),
        Scope::Onsite
    );
    let code_only = transform(json!({
        "id": "j2", "url": "https://jobs.workable.com/view/abc/dev2", "title": "Developer",
        "company": {"title": "Acme"}, "workplace": "remote", "locations": ["TELECOMMUTE"],
        "location": {"countryCode": "NL"},
        "description": "<p>Build things.</p>",
    }))
    .unwrap();
    assert_eq!(code_only.eligibility.countries, ["NL"]);
}

#[test]
fn the_description_settles_a_remote_place() {
    let job = |text: &str| {
        transform(json!({
            "id": "j1", "url": "https://jobs.workable.com/view/abc/dev", "title": "Developer",
            "company": {"title": "Acme"}, "workplace": "remote",
            "locations": ["TELECOMMUTE", "Berlin, Berlin, Germany"],
            "description": format!("<p>{text}</p>"),
        }))
        .unwrap()
        .eligibility
    };
    let named = job("We recruit remotely in EMEA.");
    assert_eq!(
        (named.scope(), named.regions),
        (Scope::Region, vec!["EMEA".to_string()])
    );
    assert_eq!(named.elsewhere, Elsewhere::Excluded);
    for wider in [
        "Fully remote, based outside the US.",
        "<strong>Location:</strong> International",
        "Work from anywhere.",
        "You have the freedom to live wherever you like.",
    ] {
        let e = job(wider);
        assert_eq!(
            (e.countries, e.elsewhere),
            (vec!["DE".to_string()], Elsewhere::Open),
            "a looser hint keeps Workable's place and may open it to everyone else: {wider}"
        );
    }
    assert_eq!(
        job("This remote position is open to candidates worldwide.").scope(),
        Scope::Worldwide
    );
    let silent = job("Build things.");
    assert_eq!(
        (silent.countries, silent.elsewhere),
        (vec!["DE".to_string()], Elsewhere::NotStated),
        "nothing said: Workable's place for its own people, unknown for the rest"
    );

    let indo = |text: &str| {
        transform(json!({
            "id": "j-id", "url": "https://jobs.workable.com/view/abc/id", "title": "Role",
            "company": {"title": "Acme"}, "workplace": "remote",
            "locations": ["TELECOMMUTE", "Indonesia"],
            "description": format!("<p>{text}</p>"),
        }))
        .unwrap()
        .eligibility
    };
    for non_limit in [
        "Location: Malaysia preferred",
        "Foreigners living in Malaysia are also welcome!",
        "Ideally based in Australia or a time zone that overlaps.",
        "Based in APAC timezones.",
        "Acme is an eCommerce agency based in Australia, founded by former operators.",
    ] {
        let e = indo(non_limit);
        assert_eq!(
            e.countries,
            vec!["ID".to_string()],
            "non-limiting description must not replace Workable's board country: {non_limit} -> {e:?}"
        );
        assert!(
            e.regions.is_empty(),
            "non-limiting description must not replace Workable's board country with a region: {non_limit} -> {e:?}"
        );
    }
}
