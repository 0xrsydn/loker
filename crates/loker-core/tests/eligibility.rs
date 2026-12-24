use loker_core::normalize::eligibility_from_text;
use loker_core::verdict::{VerdictKind, Viewer, eligible_for};

#[test]
fn location_text_to_verdict() {
    use VerdictKind::*;
    let viewer = Viewer {
        country: "ID".into(),
        tz: Some(7.0),
        accept_onsite_in: Vec::new(),
    };
    let cases: &[(&str, Option<bool>, VerdictKind)] = &[
        ("Indonesia; Malaysia", Some(true), Yes),
        ("Hong Kong; Singapore; Taiwan", Some(true), No),
        ("APAC", Some(true), Yes),
        ("Southeast Asia", Some(true), Yes),
        ("EMEA", Some(true), No),
        ("LATAM", Some(true), No),
        ("Europe; Indonesia", Some(true), Yes),
        ("Anywhere", Some(true), Yes),
        ("Remote", Some(true), Unknown),
        ("Hong Kong; Singapore; Taiwan", None, No),
        ("Indonesia; Malaysia; Philippines", None, Maybe),
        ("APAC; Hong Kong", None, Maybe),
        ("Berlin", None, No),
        ("Remote - Warsaw", Some(true), No),
        ("Jakarta", Some(true), Maybe),
        ("Remote, Colorado", Some(true), No),
        ("", None, Unknown),
        ("Singapore", Some(false), No),
        ("Idaho Falls, ID", None, No),
        ("Bandung, ID", None, Maybe),
    ];
    for &(text, remote, want) in cases {
        let e = eligibility_from_text(text, remote);
        let v = eligible_for(&e, &viewer);
        assert_eq!(
            v.kind, want,
            "{text:?} remote={remote:?}: {} ({e:?})",
            v.reason
        );
    }
}

#[test]
fn a_code_after_a_place_is_read_as_its_state_or_its_country() {
    let cases: &[(&str, &[&str])] = &[
        ("San Francisco, CA", &["US"]),
        ("Westminster, CO", &["US"]),
        ("Chicago, IL", &["US"]),
        ("Arlington, VA", &["US"]),
        ("Idaho Falls, ID", &["US"]),
        ("Indianapolis, IN", &["US"]),
        ("San Francisco, CA | New York City, NY", &["US"]),
        ("Austin, TX; Toronto, ON", &["CA", "US"]),
        ("Vancouver, BC", &["CA"]),
        ("London, ON", &["CA"]),
        ("Dublin, CA", &["US"]),
        ("Mumbai, MH", &["IN"]),
        ("Thane, MH, India", &["IN"]),
        ("Chennai, TN", &["IN"]),
        ("Perth, WA", &["AU"]),
        ("Campinas, SP", &["BR"]),
        ("Jakarta, ID", &["ID"]),
        ("Bandung, ID", &["ID"]),
        ("Berlin, DE", &["DE"]),
        ("Dublin, IE", &["IE"]),
        ("Islamabad, PK", &["PK"]),
        ("London, UK", &["GB"]),
        ("Toronto, CA", &["CA"]),
        ("Fermo, FM, Italy", &["IT"]),
        ("Munich, BY, Germany", &["DE"]),
        ("London, ON, Canada", &["CA"]),
        ("London, UK, France", &["FR", "GB"]),
        ("Germany, UK, France", &["DE", "FR", "GB"]),
        ("ID - Boise", &[]),
        ("ID-Boise", &[]),
        ("IN - Indianapolis", &[]),
        ("DE - Wilmington", &[]),
        ("AL - Birmingham", &[]),
        ("CA - San Francisco", &["US"]),
        ("CO - Denver", &["US"]),
        ("GA - Atlanta", &["US"]),
        ("MA - Boston", &["US"]),
        ("PA - Philadelphia", &["US"]),
        ("DE - Berlin", &["DE"]),
        ("IN - Pune", &["IN"]),
        ("CA - Toronto", &["CA"]),
        ("ID - Jakarta", &["ID"]),
        ("AU - Sydney", &["AU"]),
        ("UK - London", &["GB"]),
        ("US - Dallas", &["US"]),
        ("VA, US", &["US"]),
        ("DE, France", &["DE", "FR"]),
        ("ID, Malaysia", &["ID", "MY"]),
        ("Remote (US)", &["US"]),
        ("Remote, CA", &["CA"]),
        ("Europe, DE", &["DE"]),
    ];
    for &(text, want) in cases {
        let e = eligibility_from_text(text, None);
        assert_eq!(e.countries, want, "{text:?}: {e:?}");
    }
    let near_a_city = eligibility_from_text("New York, NY", Some(true));
    assert_eq!(
        near_a_city.evidence.as_deref(),
        Some("names a city, not where remote work may be done from")
    );
}

#[test]
fn stated_location_shapes_and_workplace_words() {
    use loker_core::model::Workplace;
    type Case = (
        &'static str,
        Option<bool>,
        Workplace,
        &'static [&'static str],
        &'static [&'static str],
    );
    let cases: &[Case] = &[
        (
            "The Netherlands",
            Some(true),
            Workplace::Remote,
            &["NL"],
            &[],
        ),
        (
            "The Philippines (Remote)",
            None,
            Workplace::Remote,
            &["PH"],
            &[],
        ),
        ("India - Pune", None, Workplace::Unknown, &["IN"], &[]),
        ("AU - Sydney", None, Workplace::Unknown, &["AU"], &[]),
        ("Israel - Raanana", None, Workplace::Unknown, &["IL"], &[]),
        ("Spain - Barcelona", None, Workplace::Unknown, &["ES"], &[]),
        ("Australia - Sydney", None, Workplace::Unknown, &["AU"], &[]),
        (
            "Remote, AMER",
            Some(true),
            Workplace::Remote,
            &[],
            &["Americas"],
        ),
        (
            "Remote-NAMER",
            Some(true),
            Workplace::Remote,
            &[],
            &["North America"],
        ),
        ("US Full-time", Some(true), Workplace::Remote, &["US"], &[]),
        (
            "United States - Central (Remote)",
            None,
            Workplace::Remote,
            &["US"],
            &[],
        ),
        (
            "Remote (US + Canada Only)",
            Some(true),
            Workplace::Remote,
            &["CA", "US"],
            &[],
        ),
        ("Home based - Worldwide", None, Workplace::Remote, &[], &[]),
        ("Home based - EMEA", None, Workplace::Remote, &[], &["EMEA"]),
        ("Hybrid", None, Workplace::Hybrid, &[], &[]),
        (
            "Hybrid - New York, NY",
            None,
            Workplace::Hybrid,
            &["US"],
            &[],
        ),
        ("In-Office", None, Workplace::Onsite, &[], &[]),
        ("Distributed", None, Workplace::Remote, &[], &[]),
        ("New York Office", None, Workplace::Unknown, &["US"], &[]),
        ("UAE", Some(true), Workplace::Remote, &["AE"], &[]),
        ("London, England", None, Workplace::Unknown, &["GB"], &[]),
    ];
    for &(text, remote, workplace, countries, regions) in cases {
        let e = eligibility_from_text(text, remote);
        assert_eq!(
            (e.workplace, e.countries.as_slice(), e.regions.as_slice()),
            (
                workplace,
                countries
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
                    .as_slice(),
                regions
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
                    .as_slice()
            ),
            "{text:?} remote={remote:?}: {e:?}"
        );
    }
    assert_eq!(eligibility_from_text("Hybrid", None).onsite_city, None);
    assert_eq!(eligibility_from_text("In-Office", None).onsite_city, None);
    assert_eq!(
        eligibility_from_text("Hybrid - New York, NY", None)
            .onsite_city
            .as_deref(),
        Some("Hybrid - New York, NY")
    );
    assert_eq!(
        eligibility_from_text("Home based - Worldwide", None).scope(),
        loker_core::model::Scope::Worldwide
    );
}
