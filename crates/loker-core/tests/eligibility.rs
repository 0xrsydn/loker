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

#[test]
fn iso_names_ambiguous_shorts_and_aliases() {
    use loker_core::country::to_alpha2;
    let name_cases: &[(&str, Option<&str>)] = &[
        ("Korea", Some("KR")),
        ("Korea, Republic of", Some("KR")),
        ("Korea (Republic of)", Some("KR")),
        ("Republic of Korea", Some("KR")),
        ("Korea, South", Some("KR")),
        ("North Korea", Some("KP")),
        ("Korea, North", Some("KP")),
        ("Democratic People's Republic of Korea", Some("KP")),
        ("Korea (Democratic People's Republic of)", Some("KP")),
        ("Korea, Democratic People's Republic of", Some("KP")),
        ("Korea, Democratic People’s Republic of", Some("KP")),
        ("Bolivia, Plurinational State of", Some("BO")),
        ("Taiwan (Province of China)", Some("TW")),
        ("Congo (Democratic Republic of the)", Some("CD")),
        ("Congo, The Democratic Republic of the", Some("CD")),
        ("Democratic Republic of Congo", Some("CD")),
        ("Congo - Kinshasa", Some("CD")),
        ("DRC", Some("CD")),
        ("Congo", Some("CG")),
        ("Congo - Brazzaville", Some("CG")),
        ("Virgin Islands (U.S.)", Some("VI")),
        ("Virgin Islands, U.S.", Some("VI")),
        ("U.S. Virgin Islands", Some("VI")),
        ("Virgin Islands (British)", Some("VG")),
        ("Virgin Islands, British", Some("VG")),
        ("British Virgin Islands", Some("VG")),
        ("Virgin Islands", None),
        ("North Macedonia", Some("MK")),
        ("Bosnia", Some("BA")),
        ("Bosnia & Herzegovina", Some("BA")),
        ("Vatican City", Some("VA")),
        ("Holy See (Vatican City State)", Some("VA")),
        ("Eswatini", Some("SZ")),
        ("Micronesia, Federated States of", Some("FM")),
        ("Great Britain", Some("GB")),
        ("Britain", Some("GB")),
        ("U.K.", Some("GB")),
        ("U.S.", Some("US")),
        ("U.S.A.", Some("US")),
        ("U.A.E.", Some("AE")),
        ("KSA", Some("SA")),
        ("Hong Kong SAR", Some("HK")),
        ("Hong Kong SAR China", Some("HK")),
        ("Mainland China", Some("CN")),
        ("Republic of Ireland", Some("IE")),
        ("Slovak Republic", Some("SK")),
        ("Palestinian Territories", Some("PS")),
        ("East Timor", Some("TL")),
        ("Myanmar (Burma)", Some("MM")),
        ("Burma", Some("MM")),
        ("Trinidad & Tobago", Some("TT")),
        ("Turkiye", Some("TR")),
        ("Curacao", Some("CW")),
        ("Côte d’Ivoire", Some("CI")),
        ("México", Some("MX")),
        ("Holland", Some("NL")),
        ("Deutschland", Some("DE")),
        ("España", Some("ES")),
        ("Italia", Some("IT")),
        ("Polska", Some("PL")),
        ("Österreich", Some("AT")),
        ("Schweiz", Some("CH")),
        ("Suisse", Some("CH")),
        ("Belgique", Some("BE")),
        ("België", Some("BE")),
        ("Nederland", Some("NL")),
        ("Sverige", Some("SE")),
        ("Danmark", Some("DK")),
        ("Norge", Some("NO")),
        ("Suomi", Some("FI")),
        ("Frankreich", Some("FR")),
        ("Allemagne", Some("DE")),
    ];
    for &(name, want) in name_cases {
        assert_eq!(to_alpha2(name), want, "{name:?}");
    }

    let text_cases: &[(&str, &[&str])] = &[
        ("Korea", &["KR"]),
        ("Korea (Republic of)", &["KR"]),
        ("Korea, Republic of (Remote)", &["KR"]),
        ("Korea, Democratic People's Republic of", &["KP"]),
        ("Remote (Korea, Democratic People's Republic of)", &["KP"]),
        ("Seoul, Seoul, Korea, republic of", &["KR"]),
        (
            "Kinshasa, Kinshasa, Congo (Democratic Republic of the)",
            &["CD"],
        ),
        ("Congo, The Democratic Republic of the", &["CD"]),
        ("Congo, Democratic Republic of the (Remote)", &["CD"]),
        ("Virgin Islands (U.S.)", &["VI"]),
        ("Virgin Islands, U.S.", &["VI"]),
        ("Virgin Islands, U.S. (Remote)", &["VI"]),
        ("Remote (Virgin Islands, U.S.)", &["VI"]),
        ("Remote - Virgin Islands, U.S.", &["VI"]),
        ("Virgin Islands (British)", &["VG"]),
        ("Holy See (Vatican City State)", &["VA"]),
        ("Micronesia, Federated States of", &["FM"]),
        ("Bolivia (Plurinational State of)", &["BO"]),
        ("Moldova (Republic of)", &["MD"]),
        ("Congo - Kinshasa", &["CD"]),
        ("Congo - Brazzaville", &["CG"]),
        ("North Macedonia; Bosnia", &["BA", "MK"]),
    ];
    for &(text, want) in text_cases {
        let e = eligibility_from_text(text, Some(true));
        assert_eq!(e.countries, want, "{text:?}: {e:?}");
    }
    assert_eq!(
        eligibility_from_text("Bolivia (Plurinational State of)", Some(true)).evidence,
        None
    );
    assert_eq!(
        eligibility_from_text("Moldova (Republic of)", Some(true)).evidence,
        None
    );
}

#[test]
fn namesakes_and_state_country_collisions() {
    let cases: &[(&str, &[&str])] = &[
        ("Atlanta, Georgia, United States", &["US"]),
        ("Atlanta, Georgia", &["US"]),
        ("Duluth, Georgia, United States", &["US"]),
        ("Georgia, United States", &["US"]),
        ("Georgia, USA, Remote", &["US"]),
        (
            "New York; Maryland; Massachusetts; Virginia; Connecticut; Georgia; Pennsylvania; New Hampshire",
            &["US"],
        ),
        ("Remote - Georgia; Remote - Texas", &["US"]),
        ("Tbilisi, Georgia", &["GE"]),
        ("Georgia", &["GE"]),
        ("Remote - Georgia", &["GE"]),
        ("Armenia; Georgia; Kazakhstan", &["AM", "GE", "KZ"]),
        (
            "United States of America; Armenia; Georgia; Belarus",
            &["AM", "BY", "GE", "US"],
        ),
        ("London, Ontario", &["CA"]),
        ("London, Ontario, Canada", &["CA"]),
        ("Dublin, Ohio", &["US"]),
        ("Dublin, California, United States", &["US"]),
        ("Lagos, Faro District, Portugal", &["PT"]),
        ("Guadalajara, Guadalajara, Spain", &["ES"]),
        ("Manchester, New Hampshire, United States", &["US"]),
        ("Berlin, New Hampshire, United States", &["US"]),
        ("Vienna, Virginia, United States", &["US"]),
        ("Berlin, United States", &["US"]),
        ("Buenos Aires, United States", &["US"]),
        ("Wyoming, NSW", &["AU"]),
        ("Wyoming, NSW, Australia", &["AU"]),
        ("New Brunswick, New Jersey", &["US"]),
        ("New Brunswick, New Jersey, United States", &["US"]),
        ("Lebanon, Ohio, United States", &["US"]),
        ("Holland, MI, United States", &["US"]),
        ("Peru, Illinois, United States", &["US"]),
        ("Colombia, South Carolina, United States", &["US"]),
        ("Portland, OR Office", &["US"]),
        ("Tigard, OR only", &["US"]),
        ("Tigard, OR + Shanghai, China", &["CN", "US"]),
        ("London, New York", &["GB", "US"]),
        ("Paris, Berlin", &["DE", "FR"]),
        (
            "London, Paris, Toronto, New York",
            &["CA", "FR", "GB", "US"],
        ),
        ("London, UK, France", &["FR", "GB"]),
        ("Germany, UK, France", &["DE", "FR", "GB"]),
        ("Canada, USA", &["CA", "US"]),
        ("London or Paris", &["FR", "GB"]),
        ("United Kingdom, Ireland or Poland", &["GB", "IE", "PL"]),
        ("Hong Kong, China", &["CN", "HK"]),
        ("Jakarta, Singapore", &["ID", "SG"]),
        ("Jakarta, Kuala Lumpur, Malaysia", &["ID", "MY"]),
        ("Kuala Lumpur, Jakarta, Indonesia", &["ID", "MY"]),
        ("Bangkok, Jakarta, Indonesia", &["ID", "TH"]),
        ("New York, London, United Kingdom", &["GB", "US"]),
        ("Paris, Berlin, Germany", &["DE", "FR"]),
        ("London, Berlin, Germany; Paris", &["DE", "FR", "GB"]),
        ("Paris, Austin, Texas", &["FR", "US"]),
        ("Jakarta, Australia, Japan", &["AU", "ID", "JP"]),
        ("Jakarta, Kuala Lumpur, Australia", &["AU", "ID", "MY"]),
        ("Paris, London, Canada", &["CA", "FR", "GB"]),
        ("US, Canada, Georgia", &["CA", "GE", "US"]),
        ("US, Canada, Texas", &["CA", "US"]),
        ("Turkey, Texas", &["TR", "US"]),
        ("China, Maine", &["CN", "US"]),
        ("Holland, MI", &["US"]),
        ("Lebanon, NH", &["US"]),
        ("Texas, Georgia", &["US"]),
        ("Jakarta, Australia, Sydney", &["AU", "ID"]),
        ("Jakarta, Texas, New York", &["ID", "US"]),
        ("New York, London, Ontario", &["CA", "US"]),
        ("London, Canada, Toronto", &["CA", "GB"]),
        ("Jakarta, SG", &["ID", "SG"]),
        ("Jakarta, HK", &["HK", "ID"]),
        ("Jakarta, SG, Malaysia", &["ID", "MY", "SG"]),
        ("Paris, UK, Germany", &["DE", "FR", "GB"]),
        ("London, US, Germany", &["DE", "GB", "US"]),
        ("Austin, TX, Canada", &["CA", "US"]),
        ("San Francisco, CA, Germany", &["DE", "US"]),
        ("Toronto, ON, United States", &["CA", "US"]),
        ("California, United Kingdom", &["GB", "US"]),
        ("Texas, Canada", &["CA", "US"]),
        ("Ontario, Germany", &["CA", "DE"]),
        ("Dublin, OH, United States", &["US"]),
        ("London, ON, Canada", &["CA"]),
        ("Madrid, MD, Spain", &["ES"]),
        ("Berlin, Georgia, Jakarta", &["DE", "GE", "ID"]),
        ("Kuala Lumpur, Singapore, Jakarta", &["ID", "MY", "SG"]),
        (
            "Bangkok, Hong Kong, Singapore, Jakarta",
            &["HK", "ID", "SG", "TH"],
        ),
        ("Paris, Monaco", &["FR", "MC"]),
        ("Rome, Vatican City", &["IT", "VA"]),
        ("Jakarta, London, UK, Berlin, Germany", &["DE", "GB", "ID"]),
        ("Georgia, United States, Canada", &["CA", "GE", "US"]),
    ];
    for &(text, want) in cases {
        let e = eligibility_from_text(text, None);
        assert_eq!(e.countries, want, "{text:?}: {e:?}");
    }
    let apac = eligibility_from_text("Asia-Pacific", None);
    assert_eq!(apac.regions, ["APAC"]);
    assert!(apac.countries.is_empty());
}

#[test]
fn joined_wording_and_wrapper_phrases() {
    let cases: &[(&str, &[&str])] = &[
        ("Anywhere in France, Belgium, Spain", &["BE", "ES", "FR"]),
        ("Anywhere in Belgium, France", &["BE", "FR"]),
        ("Anywhere in Québec", &["CA"]),
        ("London - Remote in the UK", &["GB"]),
        ("Berlin, Remote in Germany", &["DE"]),
        ("Based in France", &["FR"]),
        ("Australia- Melbourne", &["AU"]),
        ("Remote- Ireland", &["IE"]),
        ("Remote- US", &["US"]),
        ("Remote- Canada", &["CA"]),
        ("Romania-Bucharest Office", &["RO"]),
        ("Romania-Timisoara Office", &["RO"]),
        ("Belgium-Brussels Office", &["BE"]),
        ("Canada-British Columbia-Remote", &["CA"]),
        ("Remote-California", &["US"]),
        ("Ile-de-France", &["FR"]),
        ("ID-Boise", &[]),
        ("Non-US", &[]),
        ("Non-Germany", &[]),
        ("Ex-Europe", &[]),
        ("Guinea-Bissau", &["GW"]),
        ("Timor-Leste", &["TL"]),
        ("UAE Abu Dhabi", &["AE"]),
        ("Toronto Canada", &["CA"]),
        ("Benin City", &[]),
        ("London & San Francisco", &["GB", "US"]),
        ("Canada and US Remote", &["CA", "US"]),
        ("Canada (Remote) and US (Remote)", &["CA", "US"]),
        ("Gurgaon, Bangkok, Pune & Kuala Lumpur", &["IN", "MY", "TH"]),
        ("US Remote & Travel", &["US"]),
        ("UK Remote & Travel", &["GB"]),
        ("Bosnia and Herzegovina", &["BA"]),
        ("Bosnia & Herzegovina", &["BA"]),
        ("Trinidad and Tobago", &["TT"]),
        ("Trinidad & Tobago", &["TT"]),
        ("Antigua and Barbuda", &["AG"]),
        ("Angers, Maine-et-Loire, France", &["FR"]),
        ("Southend-on-Sea, England, United Kingdom", &["GB"]),
        ("Southend-on-Sea", &[]),
    ];
    for &(text, want) in cases {
        let e = eligibility_from_text(text, None);
        assert_eq!(e.countries, want, "{text:?}: {e:?}");
    }
    assert!(
        eligibility_from_text("Southend-on-Sea, England, United Kingdom", None)
            .regions
            .is_empty()
    );
    assert!(
        eligibility_from_text("Southend-on-Sea", None)
            .regions
            .is_empty()
    );
}

#[test]
fn all_review_rows_stay_fixed() {
    let cases: &[(&str, &[&str])] = &[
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
        ("Jakarta, Singapore", &["ID", "SG"]),
        ("Jakarta, Kuala Lumpur, Malaysia", &["ID", "MY"]),
        ("Kuala Lumpur, Jakarta, Indonesia", &["ID", "MY"]),
        ("Bangkok, Jakarta, Indonesia", &["ID", "TH"]),
        ("New York, London, United Kingdom", &["GB", "US"]),
        ("Paris, Berlin, Germany", &["DE", "FR"]),
        ("US, Canada, Georgia", &["CA", "GE", "US"]),
        ("London, Ontario", &["CA"]),
        ("Dublin, Ohio, United States", &["US"]),
        ("Lagos, Faro District, Portugal", &["PT"]),
        ("Guadalajara, Guadalajara, Spain", &["ES"]),
        ("Buenos Aires, United States", &["US"]),
        ("Lebanon, Ohio, United States", &["US"]),
        ("Wyoming, NSW, Australia", &["AU"]),
        ("Atlanta, Georgia, United States", &["US"]),
        ("US, UK, Canada", &["CA", "GB", "US"]),
        ("Remote (US, UK, Canada)", &["CA", "GB", "US"]),
        ("Remote - US, UK, Canada", &["CA", "GB", "US"]),
        ("UK, US, Canada", &["CA", "GB", "US"]),
        ("US, UK, Germany", &["DE", "GB", "US"]),
        ("US, UK", &["GB", "US"]),
        ("UK, US", &["GB", "US"]),
        ("US, CA, UK", &["CA", "GB", "US"]),
        ("US, CA", &["US"]),
        ("US, UK, CA", &["CA", "GB", "US"]),
        ("US, UK, Georgia", &["GB", "GE", "US"]),
        ("US, UK, AU, Canada", &["AU", "CA", "GB", "US"]),
        ("SG, MY, Indonesia", &["ID", "MY", "SG"]),
        ("US, SG, Indonesia", &["ID", "SG", "US"]),
        ("SG, ID, Malaysia", &["ID", "MY", "SG"]),
        ("ID, SG", &["ID", "SG"]),
        ("ID, MY, SG", &["ID", "MY", "SG"]),
        ("ID, Singapore", &["ID", "SG"]),
        ("Singapore, ID", &["ID", "SG"]),
        ("Malaysia, ID, Singapore", &["ID", "MY", "SG"]),
        ("US, DE, France", &["DE", "FR", "US"]),
        ("DE, FR, Spain", &["DE", "ES", "FR"]),
        ("UK, DE, Netherlands", &["DE", "GB", "NL"]),
        ("US, IN, Philippines", &["IN", "PH", "US"]),
        ("US, Canada, UK", &["CA", "GB", "US"]),
        ("USA, UK, Canada", &["CA", "GB", "US"]),
        ("San Francisco, CA, US", &["US"]),
        ("Remote, CA, US", &["US"]),
        ("CA, US, AZ, US, UT, US - Remote", &["US"]),
        ("Athens, Georgia, United States", &["US"]),
        ("Rome, Georgia, United States", &["US"]),
        ("Dublin, Georgia, United States", &["US"]),
        ("Dublin, GA, United States", &["US"]),
        ("Milan, Tennessee, United States", &["US"]),
    ];
    for &(text, want) in cases {
        let e = eligibility_from_text(text, None);
        assert_eq!(e.countries, want, "{text:?}: {e:?}");
    }
    let apac = eligibility_from_text("Asia-Pacific", None);
    assert_eq!(apac.regions, ["APAC"]);
    assert!(apac.countries.is_empty());
}
