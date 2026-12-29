use loker_core::model::{Elsewhere, Period, Scope, Workplace};
use loker_sources::Source;
use loker_sources::jsonld::{
    extract_detail_paths, extract_job_postings, extract_sitemap_paths, parse_target, transform,
};
use serde_json::json;

#[test]
fn parses_and_rejects_jsonld_targets() {
    let valid = [
        (
            "jsonld:https://nousresearch.com/careers",
            "jsonld:nousresearch.com/careers",
            "nousresearch.com",
        ),
        (
            "jsonld:nousresearch.com/careers/",
            "jsonld:nousresearch.com/careers",
            "nousresearch.com",
        ),
        (
            "jsonld:HTTPS://Example.COM/jobs#open",
            "jsonld:example.com/jobs",
            "example.com",
        ),
        ("jsonld:example.com", "jsonld:example.com", "example.com"),
    ];
    for (input, want_id, want_host) in valid {
        let src = Source::parse(input).unwrap_or_else(|e| panic!("{input}: {e}"));
        assert_eq!(src.id(), want_id, "{input}");
        assert_eq!(src.host(), want_host, "{input}");
        assert_eq!(Source::parse(&src.id()).unwrap(), src, "round-trip {input}");
    }
    let invalid = [
        "",
        "http://example.com/careers",
        "ftp://example.com/careers",
        "localhost/careers",
        "127.0.0.1/careers",
        "user:pass@example.com/careers",
        "example.com:8443/careers",
        "example.com/careers?page=1",
        "foo.internal/careers",
    ];
    for bad in invalid {
        assert!(parse_target(bad).is_none(), "should reject {bad:?}");
        assert!(
            Source::parse(&format!("jsonld:{bad}")).is_err(),
            "should reject jsonld:{bad}"
        );
    }
}

#[test]
fn extracts_job_postings_from_ld_json_shapes() {
    let html = r#"
    <html><head>
      <script type="application/ld+json">{"@type":"Organization","name":"Acme"}</script>
      <script type="application/ld+json; charset=utf-8">
        {"@context":"https://schema.org","@type":"JobPosting","title":"Direct Role"}
      </script>
      <script type='application/ld+json'>
        {"@context":"https://schema.org","@graph":[
          {"@type":"WebPage","name":"Careers"},
          {"@type":["JobPosting","Thing"],"title":"Graph Role"}
        ]}
      </script>
      <script type="application/ld+json">
        [{"@type":"https://schema.org/JobPosting","title":"Array Role"}]
      </script>
      <script>var notJsonLd = true;</script>
    </head></html>"#;
    let postings = extract_job_postings(html);
    let titles: Vec<&str> = postings
        .iter()
        .filter_map(|v| v.get("title").and_then(|t| t.as_str()))
        .collect();
    assert_eq!(titles, ["Direct Role", "Graph Role", "Array Role"]);
}

#[test]
fn extracts_same_origin_career_sublinks_and_sitemap_entries() {
    let html = r#"
    <a href="/careers">All</a>
    <a href="/careers/software-engineer">SWE</a>
    <a href="/careers/software-engineer#apply">SWE dup</a>
    <a href="https://nousresearch.com/careers/data-engineer/">Data</a>
    <a href="ml-engineer">Relative</a>
    <a href="/careers/logo.svg">Asset</a>
    <a href="/careers?team=eng">Query</a>
    <a href="/blog/post">Other section</a>
    <a href="https://other.example/careers/other">External</a>
    <a href="mailto:recruiting@nousresearch.com">Mail</a>
    "#;
    assert_eq!(
        extract_detail_paths(html, "nousresearch.com", "/careers"),
        [
            "/careers/software-engineer",
            "/careers/data-engineer",
            "/careers/ml-engineer",
        ]
    );

    let sitemap = r#"<?xml version="1.0" encoding="UTF-8"?><urlset>
      <url><loc>https://nousresearch.com/careers</loc></url>
      <url><loc>https://nousresearch.com/careers/data-engineer</loc></url>
      <url><loc>https://nousresearch.com/blog/news</loc></url>
    </urlset>"#;
    assert_eq!(
        extract_sitemap_paths(sitemap, "nousresearch.com", "/careers"),
        ["/careers/data-engineer"]
    );
}

#[test]
fn transforms_schema_org_job_postings() {
    let nous = json!({
        "_id": "/careers/software-engineer",
        "_page_url": "https://nousresearch.com/careers/software-engineer",
        "@context": "https://schema.org",
        "@type": "JobPosting",
        "title": "Software Engineer, General",
        "description": "<p>Remote · Americas (US time zones)</p><p>Build Hermes Agent and infrastructure.</p>",
        "datePosted": "2026-09-23",
        "employmentType": "FULL_TIME",
        "hiringOrganization": {
            "@type": "Organization",
            "name": "Nous Research",
            "url": "https://nousresearch.com/"
        },
        "url": "https://nousresearch.com/careers/software-engineer",
        "jobLocationType": "TELECOMMUTE"
    });
    let job = transform("jsonld:nousresearch.com/careers", "nousresearch.com", nous).unwrap();
    assert_eq!(job.title, "Software Engineer, General");
    assert_eq!(job.company, "Nous Research");
    assert_eq!(job.employment_type.as_deref(), Some("full_time"));
    assert_eq!(
        job.posted_at.map(|d| d.format("%Y-%m-%d").to_string()),
        Some("2026-09-23".into())
    );
    assert_eq!(job.eligibility.workplace, Workplace::Remote);
    assert_eq!(job.eligibility.regions, ["Americas"]);
    assert_eq!(job.eligibility.elsewhere, Elsewhere::Excluded);

    let reqs = json!({
        "_id": "/careers/backend",
        "@type": "JobPosting",
        "title": "Senior Backend Engineer",
        "description": "<p>Build APIs.</p>",
        "hiringOrganization": {
            "name": "Acme Labs",
            "logo": { "url": "https://acme.example/logo.png" }
        },
        "jobLocationType": "TELECOMMUTE",
        "applicantLocationRequirements": [
            { "@type": "Country", "name": "US" },
            { "@type": "Country", "name": "Canada" }
        ],
        "baseSalary": {
            "@type": "MonetaryAmount",
            "currency": "USD",
            "value": {
                "@type": "QuantitativeValue",
                "minValue": 160000,
                "maxValue": 200000,
                "unitText": "YEAR"
            }
        },
        "validThrough": "2027-01-15T00:00:00Z"
    });
    let job = transform("jsonld:acme.example/careers", "acme.example", reqs).unwrap();
    assert_eq!(job.company, "Acme Labs");
    assert_eq!(
        job.company_logo.as_deref(),
        Some("https://acme.example/logo.png")
    );
    assert_eq!(job.eligibility.scope(), Scope::Countries);
    assert_eq!(job.eligibility.countries, ["CA", "US"]);
    let pay = job.pay.unwrap();
    assert_eq!(pay.base[0].period, Some(Period::Year));
    assert_eq!(pay.base[0].min, Some(160_000.0));
    assert_eq!(pay.base[0].max, Some(200_000.0));
    assert!(job.expires_at.is_some());

    let onsite = json!({
        "_id": "/careers/researcher",
        "@type": "JobPosting",
        "title": "Research Scientist",
        "description": "<p>In-person research role.</p>",
        "jobLocation": {
            "@type": "Place",
            "address": {
                "@type": "PostalAddress",
                "addressLocality": "Berlin",
                "addressCountry": "DE"
            }
        }
    });
    let job = transform("jsonld:acme.example/careers", "acme.example", onsite).unwrap();
    assert_eq!(job.company, "acme.example");
    assert_eq!(job.eligibility.workplace, Workplace::Onsite);
    assert_eq!(job.eligibility.countries, ["DE"]);
    assert_eq!(job.eligibility.onsite_city.as_deref(), Some("Berlin"));
}
