mod common;

use common::{ingest_logos, job, store};
use loker_core::model::{NewJob, Scope};
use loker_core::normalize::{MAX_LOGO_URL, logo_url};

#[test]
fn only_an_absolute_https_url_is_a_logo() {
    let long = format!("https://cdn.example/{}", "a".repeat(MAX_LOGO_URL));
    let cases: [(&str, Option<&str>); 11] = [
        (
            " https://cdn-images.himalayas.app/acme.png ",
            Some("https://cdn-images.himalayas.app/acme.png"),
        ),
        (
            "https://we-work-remotely.imgix.net/logos/1/logo.gif?w=50&h=50",
            Some("https://we-work-remotely.imgix.net/logos/1/logo.gif?w=50&h=50"),
        ),
        (
            "HTTPS://CDN.example/a.png",
            Some("https://cdn.example/a.png"),
        ),
        ("", None),
        ("   ", None),
        ("http://cdn.example/a.png", None),
        ("//cdn.example/a.png", None),
        ("/assets/logo.png", None),
        ("https:cdn.example/a.png", None),
        ("https://user:pw@cdn.example/a.png", None),
        (long.as_str(), None),
    ];
    for (input, kept) in cases {
        assert_eq!(logo_url(input).as_deref(), kept, "{input:?}");
    }
}

fn with_logo(source: &str, id: &str, logo: &str) -> NewJob {
    NewJob {
        company_logo: Some(logo.into()),
        ..job(
            source,
            id,
            "Acme",
            "Backend Engineer",
            Scope::Worldwide,
            0.9,
        )
    }
}

async fn stored_json(name: &str) -> Vec<(String, String)> {
    let path = std::env::temp_dir()
        .join(format!("loker-test-{}-{name}", std::process::id()))
        .join("loker.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    let rows = sqlx::query_as("SELECT job, content_hash FROM source_jobs ORDER BY source_job_id")
        .fetch_all(&pool)
        .await
        .unwrap();
    pool.close().await;
    rows
}

#[tokio::test]
async fn a_logo_is_stored_only_while_the_switch_is_on() {
    let s = store("logo-switch").await;
    let plain = job(
        "jobicy",
        "j1",
        "Acme",
        "Backend Engineer",
        Scope::Worldwide,
        0.9,
    );
    let logo = "https://jobicy.com/data/acme.png";
    ingest_logos(&s, "jobicy", std::slice::from_ref(&plain), false).await;
    let before = stored_json("logo-switch").await;
    assert!(!before[0].0.contains("companyLogo"), "{}", before[0].0);

    let off = ingest_logos(&s, "jobicy", &[with_logo("jobicy", "j1", logo)], false).await;
    assert_eq!(
        (off.unchanged, off.updated),
        (1, 0),
        "off: the same JSON and hash as a job with no logo"
    );
    assert_eq!(stored_json("logo-switch").await, before);
    assert_eq!(
        s.search("", None, 10, 0).await.unwrap()[0].company_logo,
        None
    );

    let on = ingest_logos(&s, "jobicy", &[with_logo("jobicy", "j1", logo)], true).await;
    assert_eq!(on.updated, 1, "turning it on updates the listing");
    let found = s.search("", None, 10, 0).await.unwrap();
    assert_eq!(found[0].company_logo.as_deref(), Some(logo));
    let wire = serde_json::to_value(&found[0]).unwrap();
    assert_eq!(wire["companyLogo"], logo, "{wire}");

    let again = ingest_logos(&s, "jobicy", &[with_logo("jobicy", "j1", logo)], false).await;
    assert_eq!(
        again.updated, 1,
        "turning it off drops it at the next ingest"
    );
    assert_eq!(stored_json("logo-switch").await, before);
    let found = s.search("", None, 10, 0).await.unwrap();
    assert_eq!(found[0].company_logo, None);
    assert!(
        serde_json::to_value(&found[0])
            .unwrap()
            .get("companyLogo")
            .is_none()
    );
}

#[test]
fn a_job_stored_before_logos_still_reads() {
    let stored =
        serde_json::to_value(job("jobicy", "j1", "Acme", "Dev", Scope::Worldwide, 0.9)).unwrap();
    assert!(stored.get("companyLogo").is_none(), "{stored}");
    let read: NewJob = serde_json::from_value(stored).unwrap();
    assert_eq!(read.company_logo, None);
}

#[tokio::test]
async fn a_merged_job_takes_the_logo_of_the_listing_that_gives_its_identity() {
    let employer = "https://cdn.example/employer.png";
    let himalayas = "https://cdn-images.himalayas.app/acme.png";
    let jobicy = "https://jobicy.com/data/acme.png";
    let listings = [
        ("jobicy", with_logo("jobicy", "j1", jobicy)),
        ("himalayas", with_logo("himalayas", "h1", himalayas)),
        ("ashby:acme", with_logo("ashby:acme", "a1", employer)),
    ];
    let logo_after = |order: &[usize]| {
        let name = format!("logo-merge-{order:?}").replace([' ', ',', '[', ']'], "");
        let order = order.to_vec();
        let listings = listings.clone();
        async move {
            let s = store(&name).await;
            for i in order {
                let (source, job) = &listings[i];
                ingest_logos(&s, source, std::slice::from_ref(job), true).await;
            }
            let jobs = s.search("", None, 10, 0).await.unwrap();
            assert_eq!(jobs.len(), 1, "one job from three listings");
            jobs[0].company_logo.clone()
        }
    };
    for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
        assert_eq!(
            logo_after(&order).await.as_deref(),
            Some(employer),
            "the employer board's logo, whatever the order: {order:?}"
        );
    }
    for order in [[0, 1], [1, 0]] {
        assert_eq!(
            logo_after(&order).await.as_deref(),
            Some(himalayas),
            "aggregators only: the first by source id: {order:?}"
        );
    }
}
