use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

struct Stub {
    base: String,
    shrink: Arc<AtomicBool>,
    log: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<Value>>>,
}

fn stub() -> Stub {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let shrink = Arc::new(AtomicBool::new(false));
    let flag = shrink.clone();
    let log = Arc::new(Mutex::new(Vec::new()));
    let served = log.clone();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let posted = bodies.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let line = String::from_utf8_lossy(&head).to_string();
            // Read a POST body to its end, so the reply doesn't reset the connection.
            let length = line
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut body = vec![0u8; length];
            let _ = stream.read_exact(&mut body);
            if let Ok(sent) = serde_json::from_slice::<Value>(&body) {
                posted.lock().unwrap().push(sent);
            }
            let target = line.split_whitespace().nth(1).unwrap_or("/").to_string();
            let path = target.split('?').next().unwrap_or_default().to_string();
            let times = {
                let mut served = served.lock().unwrap();
                served.push(target.clone());
                served
                    .iter()
                    .filter(|t| t.split('?').next() == Some(&path))
                    .count()
            };
            if matches!(
                path.as_str(),
                "/posting-api/job-board/fading" | "/api/v1/widget/accounts/fading"
            ) && times > 1
            {
                let _ = write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                continue;
            }
            if path == "/v1/boards/throttled/jobs" && times == 1 {
                let _ = write!(
                    stream,
                    "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                continue;
            }
            if let Some(bytes) = cc_block(&target) {
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let _ = stream.write_all(&bytes);
                continue;
            }
            let (status, body) = if path == "/api/v3/accounts/piedpiper/jobs" {
                workable_hybrid_page(times)
            } else {
                route(&target, flag.load(Ordering::SeqCst))
            };
            let body = match body {
                Value::String(text) => text,
                other => other.to_string(),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Stub {
        base,
        shrink,
        log,
        bodies,
    }
}

const CC_INDEXES: &str = "/cc-index/collections/CC-MAIN-2026-43/indexes";
const CC_CLUSTER: &str = "/cc-index/collections/CC-MAIN-2026-43/indexes/cluster.idx";

fn cdx_block(records: &[(&str, &str)]) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    for (key, url) in records {
        writeln!(
            gz,
            "{key} 20261001 {}",
            json!({ "url": url, "status": "200" })
        )
        .unwrap();
    }
    gz.finish().unwrap()
}

fn cc_block(target: &str) -> Option<Vec<u8>> {
    match target.strip_prefix(CC_INDEXES)? {
        "/cdx-00000.gz" => Some(cdx_block(&[
            ("co,example)/", "https://example.co/"),
            (
                "co,lever,jobs)/initech/1",
                "https://jobs.lever.co/initech/1",
            ),
        ])),
        "/cdx-00001.gz" => Some(cdx_block(&[
            (
                "com,ashbyhq,jobs)/globex/a-1",
                "https://jobs.ashbyhq.com/GLOBEX/a-1",
            ),
            (
                "io,greenhouse,boards)/acme",
                "https://boards.greenhouse.io/acme",
            ),
            (
                "io,greenhouse,boards)/robots.txt",
                "https://boards.greenhouse.io/robots.txt",
            ),
            (
                "com,workable,apply)/wonka/j/ab12cd34ef",
                "https://apply.workable.com/Wonka/j/AB12CD34EF/",
            ),
        ])),
        _ => None,
    }
}

fn cc_cluster() -> String {
    let len = |file: &str| cc_block(&format!("{CC_INDEXES}/{file}")).unwrap().len();
    format!(
        "co,example)/ 20261001\tcdx-00000.gz\t0\t{}\t1\n\
         com,ashbyhq,jobs)/globex/a-1 20261001\tcdx-00001.gz\t0\t{}\t2\n\
         org,example)/ 20261001\tcdx-00002.gz\t0\t10\t3\n",
        len("cdx-00000.gz"),
        len("cdx-00001.gz")
    )
}

fn route(target: &str, shrink: bool) -> (&'static str, Value) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match path {
        "/jobs/api/search" if query.contains("page=1") => {
            ("200 OK", json!({ "jobs": himalayas() }))
        }
        "/jobs/api/search" => ("200 OK", json!({ "jobs": [] })),
        "/jobs/api" => ("200 OK", json!({ "jobs": himalayas(), "nextCursor": null })),
        "/v1/boards/acme/jobs" | "/v1/boards/throttled/jobs" | "/v1/boards/hooli/jobs" => {
            ("200 OK", json!({ "jobs": greenhouse() }))
        }
        "/v1/boards/hooli/jobs/7" => ("200 OK", greenhouse().remove(0)),

        "/v1/boards/acmereferrals/jobs" => {
            let mut jobs = greenhouse();
            for j in &mut jobs {
                j["company_name"] = json!("Referrals Only");
            }
            ("200 OK", json!({ "jobs": jobs }))
        }
        "/api/v1/widget/accounts/wonka" => (
            "200 OK",
            json!({
                "name": "Wonka Industries",
                "jobs": [{ "title": "Chocolatier", "shortcode": "AB12CD34EF" }]
            }),
        ),
        "/v1/boards/broken/jobs" => ("500 Internal Server Error", json!({ "error": "boom" })),
        "/posting-api/job-board/globex" => {
            let mut jobs = ashby();
            if shrink {
                jobs.pop();
            }
            ("200 OK", json!({ "apiVersion": "1", "jobs": jobs }))
        }
        "/posting-api/job-board/fading" => {
            ("200 OK", json!({ "apiVersion": "1", "jobs": ashby() }))
        }
        "/posting-api/job-board/GLOBEX" => {
            ("200 OK", json!({ "apiVersion": "1", "jobs": ashby() }))
        }
        "/posting-api/job-board/Hippocratic%20AI" => {
            ("200 OK", json!({ "apiVersion": "1", "jobs": ashby() }))
        }
        "/globex" => (
            "200 OK",
            Value::String(format!(
                "<html><script>window.__appData = {};\n</script></html>",
                json!({ "organization": {
                    "name": "Globex Corporation",
                    "publicWebsite": "https://globex.example",
                    "isDemoOrg": false
                }})
            )),
        ),
        "/search" => (
            "200 OK",
            json!({
                "results": [
                    { "url": "https://jobs.ashbyhq.com/GLOBEX/a-1", "title": "Support" },
                    { "url": "https://job-boards.greenhouse.io/acme/jobs/123", "title": "Engineer" },
                    { "url": "https://jobs.ashbyhq.com/globex", "title": "Globex" },
                    { "url": "https://jobs.ashbyhq.com/api/non-user-graphql", "title": "" }
                ],
                "costDollars": { "total": 0.097 }
            }),
        ),
        "/v1/search" => (
            "200 OK",
            json!({
                "search_id": "search_1",
                "results": [
                    { "url": "https://jobs.lever.co/initech/1", "excerpts": [] },
                    { "url": "https://www.greenhouse.io/careers", "excerpts": [] }
                ],
                "usage": [{ "name": "sku_search", "count": 1 }]
            }),
        ),
        "/collinfo.json" => ("200 OK", json!([{ "id": "CC-MAIN-2026-43" }])),
        CC_CLUSTER => ("200 OK", Value::String(cc_cluster())),
        "/api/v2/remote-jobs" => ("200 OK", json!({ "jobs": jobicy() })),
        "/v0/postings/initech" if query.contains("skip=0") => ("200 OK", Value::Array(lever())),
        "/v0/postings/initech" => ("200 OK", json!([])),
        "/umbrella.recruitee.com/api/offers/" => ("200 OK", json!({ "offers": recruitee() })),
        "/api/v1/widget/accounts/piedpiper" | "/api/v1/widget/accounts/fading" => (
            "200 OK",
            json!({ "name": "Pied Piper", "jobs": workable_board_jobs() }),
        ),
        "/v1/companies/Initrode/postings" if query.contains("offset=0") => {
            let mut listed: Vec<Value> = smartrecruiters()
                .into_iter()
                .map(|mut p| {
                    p.as_object_mut().unwrap().remove("jobAd");
                    p
                })
                .collect();
            if shrink {
                listed.pop();
            }
            (
                "200 OK",
                json!({ "offset": 0, "limit": 100, "totalFound": listed.len(), "content": listed }),
            )
        }
        "/v1/companies/Initrode/postings/sr-1" => ("200 OK", smartrecruiters()[0].clone()),
        "/v1/companies/Initrode/postings/sr-2" => ("200 OK", smartrecruiters()[1].clone()),
        "/api/alpha/decisions" | "/api/beta/decisions" => (
            "200 OK",
            json!({
                "model": "test/jev",
                "answers": { "role": {
                    "type": "choice", "choice": "data_engineering", "confidence": 0.9,
                    "probabilities": { "data_engineering": 0.9, "backend": 0.1 }
                }},
                "usage": { "cost": 0.0001 }
            }),
        ),
        // Only the all-jobs feed: the category feeds 404 and are skipped.
        "/remote-jobs.rss" => ("200 OK", Value::String(weworkremotely())),
        "/jobs/sitemap.xml" => ("200 OK", Value::String(yc_sitemap())),
        "/companies/acme/jobs" => ("200 OK", Value::String(yc_page("Acme", yc_jobs().0))),
        "/companies/globex/jobs" => ("200 OK", Value::String(yc_page("Globex", yc_jobs().1))),
        "/api" => {
            let mut items = vec![json!({ "legal": "API terms: link back to Remote OK." })];
            items.extend(remoteok());
            ("200 OK", Value::Array(items))
        }
        "/cari-lowongan-kerja" => (
            "200 OK",
            json!({
                "jobs": lokerid_listed(),
                "meta": { "current_page": 1, "last_page": 2, "per_page": 21, "total": 2 }
            }),
        ),
        "/cari-lowongan-kerja/page/2" => (
            "200 OK",
            json!({
                "jobs": [],
                "meta": { "current_page": 2, "last_page": 2, "per_page": 21, "total": 2 }
            }),
        ),
        "/administrasi/staf-admin/staf-admin-dokumen-pt-contoh-jakarta-selatan.html" => {
            ("200 OK", lokerid_detail(0))
        }
        "/penjualan/e-commerce/host-live-streaming-pt-contoh-jakarta.html" => {
            ("200 OK", lokerid_detail(1))
        }
        "/v1/explore-job/job" if query.contains("page=2") => (
            "200 OK",
            json!({ "data": { "docs": [], "totalPages": 2, "page": 2 } }),
        ),
        "/v1/explore-job/job" => (
            "200 OK",
            json!({ "data": { "docs": dealls_listed(), "totalPages": 2, "page": 1 } }),
        ),
        "/v1/job-portal/job/public/slug/data-entry-86" => ("200 OK", dealls_detail(0)),
        "/v1/job-portal/job/public/slug/graphic-design-intern-2" => ("200 OK", dealls_detail(1)),
        "/sitemap_index.xml" => ("200 OK", Value::String(glints_sitemap_index())),
        "/sitemap_job_id_1.xml" => ("200 OK", Value::String(glints_sitemap_file())),
        "/api/v2-alc/graphql" => ("200 OK", glints_recent()),
        "/api/v2/job/c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f" => ("200 OK", glints_detail(0)),
        "/api/v2/job/e242311c-f3c3-4095-bee8-b172465032a9" => ("200 OK", glints_detail(1)),
        "/api/v2/job/bad00000-0000-4000-8000-000000000000" => ("200 OK", glints_detail(2)),
        "/jsonld.example/careers" => ("200 OK", Value::String(jsonld_index(shrink))),
        "/jsonld.example/careers/systems-engineer" => ("200 OK", Value::String(jsonld_detail(0))),
        "/jsonld.example/careers/research-scientist" => ("200 OK", Value::String(jsonld_detail(1))),
        _ => ("404 Not Found", json!({})),
    }
}

fn yc_sitemap() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?><urlset>
  <url><loc>https://www.ycombinator.com/companies/acme/jobs/abc-sre</loc></url>
  <url><loc>https://www.ycombinator.com/companies/acme/jobs/def-platform</loc></url>
  <url><loc>https://www.ycombinator.com/companies/globex/jobs/ghi-designer</loc></url>
</urlset>"#
        .to_string()
}

fn yc_page(name: &str, jobs: Value) -> String {
    let props = json!({
        "component": "WaasShowJobsPage",
        "props": { "jobPostings": jobs, "company": { "name": name } },
    });
    let escaped = props.to_string().replace('"', "&quot;");
    format!(
        "<html><body><div id=\"WaasShowJobsPage-react-component-1\" data-page=\"{escaped}\"></div></body></html>"
    )
}

fn yc_jobs() -> (Value, Value) {
    (
        json!([
            {
                "id": 900001,
                "title": "Site Reliability Engineer",
                "url": "/companies/acme/jobs/abc-sre",
                "companyName": "Acme",
                "location": "San Francisco, CA, US / Remote (US)",
                "type": "Full-time",
                "prettyRole": "Engineering",
                "roleSpecificType": "Backend",
                "salaryRange": "$180K - $210K",
                "equityRange": "0.10% - 0.30%",
                "visa": "Will sponsor",
                "skills": ["Kubernetes", "Go"],
                "createdAt": "2 days"
            },
            {
                "id": 900002,
                "title": "Platform Engineer",
                "url": "/companies/acme/jobs/def-platform",
                "companyName": "Acme",
                "location": "Remote (US; CA)",
                "type": "Contract",
                "prettyRole": "Engineering",
                "salaryRange": "$1",
                "visa": "US citizenship/visa not required",
                "createdAt": "about 2 months"
            }
        ]),
        json!([{
            "id": 900003,
            "title": "Product Designer",
            "url": "/companies/globex/jobs/ghi-designer",
            "companyName": "Globex",
            "location": "London, England, GB",
            "type": "Full-time",
            "prettyRole": "Design",
            "visa": "US citizen/visa only",
            "createdAt": "1 day"
        }]),
    )
}

fn weworkremotely() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss"><channel>
<title>We Work Remotely</title>
<item>
  <media:content url="https://example.invalid/logo.png" type="image/png"/>
  <title>Initrode: Site Reliability Engineer</title>
  <region>Asia Only</region>
  <category>DevOps and Sysadmin</category>
  <type>Full-Time</type>
  <skills>Kubernetes, Terraform, and Go</skills>
  <description>&lt;p&gt;Keep &lt;b&gt;production&lt;/b&gt; up.&lt;/p&gt;</description>
  <pubDate>Thu, 19 Nov 2026 16:48:31 +0000</pubDate>
  <expires_at>Fri, 01 Jan 2100 00:00:00 +0000</expires_at>
  <guid>https://weworkremotely.com/remote-jobs/initrode-site-reliability-engineer</guid>
  <link>https://weworkremotely.com/remote-jobs/initrode-site-reliability-engineer</link>
</item>
</channel></rss>"#
        .into()
}

const LATER: i64 = 4_102_444_800;

fn himalayas() -> Vec<Value> {
    vec![
        json!({
            "guid": "https://himalayas.app/companies/acme/jobs/backend-engineer",
            "title": "Backend Engineer", "companyName": "Acme",
            "companyLogo": "https://cdn-images.himalayas.app/acme.png",
            "applicationLink": "https://himalayas.app/companies/acme/jobs/backend-engineer?utm_source=api",
            "locationRestrictions": [], "timezoneRestrictions": [],
            "minSalary": 120000, "maxSalary": 150000, "currency": "USD", "salaryPeriod": "annual",
            "seniority": ["Senior"], "employmentType": "Full Time",
            "pubDate": 1_790_000_000, "expiryDate": LATER,
            "description": "<p>Build <b>APIs</b>.</p>"
        }),
        json!({
            "guid": "https://himalayas.app/companies/other/jobs/designer",
            "title": "  Designer &amp;\n Illustrator ", "companyName": "Other ",
            "applicationLink": "https://HIMALAYAS.app/companies/other/jobs/designer?utm_source=api&ref=feed",
            "locationRestrictions": ["Indonesia", "Vietnam"], "timezoneRestrictions": [7, 8],
            "seniority": [], "employmentType": "Contractor",
            "pubDate": 1_790_000_100, "expiryDate": LATER,
            "description": "<p>Design things.</p>"
        }),
    ]
}

fn greenhouse() -> Vec<Value> {
    vec![
        json!({
            "id": 101, "title": "Backend Engineer", "company_name": "Acme, Inc.",
            "absolute_url": "https://job-boards.greenhouse.io/acme/jobs/101?gh_src=x",
            "location": { "name": "Remote" },
            "first_published": "2026-09-20T10:00:00-04:00",
            "content": "&lt;p&gt;Build APIs at Acme.&lt;/p&gt;"
        }),
        json!({
            "id": 102, "title": "Data Analyst", "company_name": "Acme, Inc.",
            "absolute_url": "https://job-boards.greenhouse.io/acme/jobs/102",
            "location": { "name": "Germany; Netherlands" },
            "first_published": "2026-09-21T10:00:00-04:00",
            "content": "&lt;p&gt;Numbers.&lt;/p&gt;"
        }),
    ]
}

fn ashby() -> Vec<Value> {
    vec![
        json!({
            "id": "a-1", "title": "Frontend Engineer", "location": "Remote",
            "secondaryLocations": [], "isRemote": true, "workplaceType": "Remote", "isListed": true,
            "jobUrl": "https://jobs.ashbyhq.com/globex/a-1",
            "applyUrl": "https://jobs.ashbyhq.com/globex/a-1/application",
            "publishedAt": "2026-09-22T10:00:00.000+00:00", "employmentType": "FullTime",
            "descriptionHtml": "<p>React.</p><p>Visa sponsorship is not available.</p>",
            "compensation": {
                "compensationTierSummary": "$100K – $130K • Offers Equity",
                "compensationTiers": [{ "title": null, "components": [
                    { "compensationType": "Salary", "currencyCode": "USD", "interval": "1 YEAR",
                      "minValue": 100000, "maxValue": 130000 },
                    { "compensationType": "EquityPercentage", "currencyCode": null, "interval": "NONE",
                      "minValue": null, "maxValue": null }
                ]}]
            }
        }),
        json!({
            "id": "a-2", "title": "Support Lead", "location": "Berlin",
            "secondaryLocations": [], "isRemote": false, "workplaceType": "OnSite", "isListed": true,
            "jobUrl": "https://jobs.ashbyhq.com/globex/a-2",
            "applyUrl": "https://jobs.ashbyhq.com/globex/a-2/application",
            "publishedAt": "2026-09-23T10:00:00.000+00:00", "employmentType": "FullTime",
            "descriptionHtml": "<p>Help customers.</p>"
        }),
    ]
}

fn jobicy() -> Vec<Value> {
    vec![json!({
        "id": 9001, "url": "https://jobicy.com/jobs/9001-writer", "jobTitle": "Writer",
        "companyName": "Initech", "companyLogo": "https://jobicy.com/data/initech.webp",
        "jobGeo": "Anywhere", "jobType": "['Full-Time']", "jobLevel": "Any",
        "salaryMin": 50000, "salaryMax": 60000, "salaryCurrency": "USD", "salaryPeriod": "yearly",
        "pubDate": "2026-09-24T10:00:00+00:00", "jobDescription": "<p>Words.</p>"
    })]
}

fn lever() -> Vec<Value> {
    vec![
        json!({
            "id": "lv-1", "text": "Writer", "workplaceType": "remote", "country": "US",
            "categories": { "commitment": "Full-time", "location": "Anywhere", "allLocations": ["Anywhere"] },
            "hostedUrl": "https://jobs.lever.co/initech/lv-1",
            "applyUrl": "https://jobs.lever.co/initech/lv-1/apply",
            "createdAt": 1_790_000_000_000_i64, "description": "<p>Words.</p>",
            "lists": [{ "text": "You have", "content": "<li>A pen</li>" }], "additional": ""
        }),
        json!({
            "id": "lv-2", "text": "Office Manager", "workplaceType": "onsite", "country": "US",
            "categories": { "commitment": "Full-time", "location": "New York, NY", "allLocations": ["New York, NY"] },
            "hostedUrl": "https://jobs.lever.co/initech/lv-2",
            "applyUrl": "https://jobs.lever.co/initech/lv-2/apply",
            "createdAt": 1_790_000_100_000_i64, "description": "<p>Run the office.</p>",
            "lists": [], "additional": "",
            "salaryRange": { "currency": "USD", "interval": "per-year-salary", "min": 60000, "max": 80000 }
        }),
    ]
}

fn recruitee() -> Vec<Value> {
    vec![
        json!({
            "id": 501, "title": "Platform Engineer", "company_name": "Umbrella", "status": "published",
            "careers_url": "https://careers.umbrella.example/o/platform-engineer",
            "careers_apply_url": "https://careers.umbrella.example/o/platform-engineer/c/new",
            "remote": true, "hybrid": false, "on_site": false,
            "locations": [{ "city": "Berlin", "country": "Germany", "country_code": "DE" },
                          { "city": "Lisbon", "country": "Portugal", "country_code": "PT" }],
            "location": "Berlin, Germany", "country_code": "DE",
            "department": "Engineering", "employment_type_code": "fulltime_permanent",
            "experience_code": "mid_level",
            "salary": { "min": "5000", "max": "6500", "period": "month", "currency": "EUR" },
            "published_at": "2026-09-25 10:00:00 UTC", "close_at": null,
            "description": "<p>Run the platform.</p>", "requirements": "<ul><li>Rust</li></ul>"
        }),
        json!({
            "id": 502, "title": "Office Manager", "company_name": "Umbrella", "status": "published",
            "careers_url": "https://careers.umbrella.example/o/office-manager",
            "remote": false, "hybrid": true, "on_site": false,
            "locations": [{ "city": "Amsterdam", "country": "Netherlands", "country_code": "NL" }],
            "employment_type_code": "parttime_permanent",
            "salary": { "min": null, "max": null, "period": "month", "currency": "EUR" },
            "published_at": "2026-09-26 10:00:00 UTC",
            "description": "<p>Keep the office running.</p>", "requirements": ""
        }),
    ]
}

fn smartrecruiters() -> Vec<Value> {
    let posting = |id: &str, title: &str, location: Value, text: &str| {
        json!({
            "id": id, "name": title, "visibility": "PUBLIC", "active": true,
            "releasedDate": "2026-09-27T10:00:00.000Z", "jobAdId": format!("ad-{id}"),
            "company": { "identifier": "Initrode", "name": "Initrode Group" },
            "location": location,
            "typeOfEmployment": { "id": "permanent", "label": "Full-time" },
            "experienceLevel": { "id": "mid_senior_level", "label": "Mid-Senior Level" },
            "function": { "id": "engineering", "label": "Engineering" },
            "postingUrl": format!("https://jobs.smartrecruiters.com/Initrode/{id}-x"),
            "applyUrl": format!("https://jobs.smartrecruiters.com/Initrode/{id}-x?oga=true"),
            "jobAd": { "sections": {
                "jobDescription": { "title": "Job Description", "text": text },
                "qualifications": { "title": "Qualifications", "text": "<p>5+ years of experience.</p>" }
            }}
        })
    };
    vec![
        posting(
            "sr-1",
            "Site Reliability Engineer",
            json!({ "city": "Warsaw", "country": "pl", "remote": true, "hybrid": false,
                    "fullLocation": "Warsaw, Poland" }),
            "<p>Keep it up.</p>",
        ),
        posting(
            "sr-2",
            "Plant Technician",
            json!({ "city": "Lyon", "country": "fr", "remote": false, "hybrid": false,
                    "fullLocation": "Lyon, France" }),
            "<p>Fix machines.</p>",
        ),
    ]
}

fn remoteok() -> Vec<Value> {
    vec![json!({
        "id": "777", "slug": "remote-frontend-engineer-globex-777", "position": "Frontend Engineer",
        "company": "Globex", "location": "Worldwide", "tags": ["react", "typescript"],
        "url": "https://remoteOK.com/remote-jobs/remote-frontend-engineer-globex-777",
        "apply_url": "https://remoteOK.com/remote-jobs/remote-frontend-engineer-globex-777",
        "salary_min": 90000, "salary_max": 110000, "date": "2026-09-25T10:00:00+00:00",
        "description": "<p>React at Globex.</p>"
    })]
}

fn lokerid_listed() -> Vec<Value> {
    let jobs = [
        json!({
            "id": 15900001,
            "slug": "staf-admin-dokumen-pt-contoh-jakarta-selatan",
            "company_id": 1001,
            "company_name": "PT Contoh",
            "company_image": null,
            "category": "Staf Admin",
            "title": "Staff Admin Dokumen",
            "status": "publish",
            "location": "Jakarta Selatan",
            "job_type": "Full Time",
            "level": { "id": 7442, "name": "Staff / Officer", "slug": "staff-officer", "parent_id": 0 },
            "post_date": "2026-12-16 09:00:00",
            "published_at": "2026-12-16 09:05:00",
            "closed_at": null,
            "post_modified": "2026-12-16 09:05:00",
            "need_urgent": false,
            "isPremium": false,
            "is_premium": false,
            "is_from_register": false,
            "is_hide_salary": false,
            "is_remote": false,
            "job_salary": "Rp4 – 5 Juta",
            "salary": { "id": 1, "name": "Rp4 – 5 Juta", "slug": "rp4-5-juta" },
            "salary_min": 4000000,
            "salary_max": 5000000,
            "job_location_type_id": 1,
            "job_location_type": { "id": 1, "name": "Dikantor", "slug": "dikantor" },
            "company_slug": "pt-contoh",
            "categories": [{ "id": 10, "name": "Staf Admin", "slug": "staf-admin",
                             "parent": { "id": 11, "name": "Administrasi", "slug": "administrasi" } }],
            "locations": [{ "id": 20, "name": "Jakarta Selatan", "slug": "jakarta-selatan",
                            "parent": { "id": 21, "name": "DKI Jakarta", "slug": "jakarta" } }],
            "educations": [{ "id": 6339, "name": "SMA / SMK / STM", "slug": "sma-smk-stm" }],
            "experiences": [],
            "industries": [],
            "job_skills": [{ "id": 1, "name": "Administrasi", "slug": "administrasi" }],
            "types": [{ "id": 7262, "name": "Full Time", "slug": "purna-waktu" }],
            "applied": false,
            "offered": false,
            "bookmarked": false
        }),
        json!({
            "id": 15900002,
            "slug": "host-live-streaming-pt-contoh-jakarta",
            "company_id": 1002,
            "company_name": "PT Contoh Media",
            "company_image": null,
            "category": "E-Commerce & Marketplace",
            "title": "Host Live Streaming TikTok (WFH)",
            "status": "publish",
            "location": "Jakarta Selatan",
            "job_type": "Part Time",
            "level": { "id": 7441, "name": "Junior / Entry Level", "slug": "junior-entry-level", "parent_id": 0 },
            "post_date": "2026-12-16 10:00:00",
            "published_at": "2026-12-16 10:05:00",
            "closed_at": null,
            "post_modified": "2026-12-16 10:05:00",
            "need_urgent": false,
            "isPremium": false,
            "is_premium": false,
            "is_from_register": false,
            "is_hide_salary": true,
            "is_remote": true,
            "job_salary": "Rp20 Juta Lebih",
            "salary": { "id": 2, "name": "Rp20 Juta Lebih", "slug": "lebih-dari-rp-20-juta" },
            "salary_min": 3648000,
            "salary_max": 29184000,
            "job_location_type_id": 2,
            "job_location_type": { "id": 2, "name": "Remote", "slug": "remote" },
            "company_slug": "pt-contoh-media",
            "categories": [{ "id": 12, "name": "E-Commerce & Marketplace", "slug": "e-commerce",
                             "parent": { "id": 13, "name": "Sales / Penjualan", "slug": "penjualan" } }],
            "locations": [{ "id": 20, "name": "Jakarta Selatan", "slug": "jakarta-selatan",
                            "parent": { "id": 21, "name": "DKI Jakarta", "slug": "jakarta" } }],
            "educations": [],
            "experiences": [],
            "industries": [],
            "job_skills": [{ "id": 2, "name": "Live Streaming", "slug": "live-streaming" }],
            "types": [{ "id": 7250, "name": "Part Time", "slug": "paruh-waktu" }],
            "applied": false,
            "offered": false,
            "bookmarked": false
        }),
    ];
    jobs.to_vec()
}

fn lokerid_detail(index: usize) -> Value {
    let listed = lokerid_listed();
    let listing = listed[index].clone();
    let (ld_json, content, benefits, company) = if index == 0 {
        (
            json!({
                "@context": "https://schema.org",
                "@type": "JobPosting",
                "datePosted": "2026-12-16T09:05:00+07:00",
                "description": "<p>Manage <strong>office</strong> documents.</p><ul><li>Filing</li></ul>",
                "hiringOrganization": { "@type": "Organization", "name": "PT Contoh" },
                "jobLocation": { "@type": "Place", "address": {
                    "@type": "PostalAddress", "addressLocality": "Jakarta Selatan",
                    "addressRegion": "DKI Jakarta", "addressCountry": "ID"
                }},
                "employmentType": "FULL_TIME",
                "title": "Staff Admin Dokumen"
            }),
            "Manage office documents.",
            Some("BPJS"),
            json!({ "id": 1001, "name": "PT Contoh", "slug": "pt-contoh",
                    "description": "A company.", "city": null, "industry": null, "company_size": null }),
        )
    } else {
        (
            json!({
                "@context": "https://schema.org",
                "@type": "JobPosting",
                "datePosted": "2026-12-16T10:05:00+07:00",
                "description": "<p>Host live streaming from home.</p>",
                "hiringOrganization": { "@type": "Organization", "name": "PT Contoh Media" },
                "jobLocation": { "@type": "Place", "address": {
                    "@type": "PostalAddress", "addressLocality": "Jakarta Selatan",
                    "addressRegion": "DKI Jakarta", "addressCountry": "ID"
                }},
                "employmentType": "PART_TIME",
                "title": "Host Live Streaming TikTok (WFH)"
            }),
            "Host live streaming from home.",
            None,
            json!({ "id": 1002, "name": "PT Contoh Media", "slug": "pt-contoh-media",
                    "description": "Another company.", "city": null, "industry": null, "company_size": null }),
        )
    };
    let mut job = listing;
    let obj = job.as_object_mut().unwrap();
    obj.insert("ld_json".into(), ld_json);
    obj.insert("content".into(), json!(content));
    obj.insert("job_description".into(), json!(format!("<p>{content}</p>")));
    obj.insert("qualifications".into(), json!(""));
    obj.insert("responsibilities".into(), json!(""));
    obj.insert("job_benefits".into(), json!(benefits));
    obj.insert("screening_questions".into(), json!([]));
    if index == 0 {
        obj.insert("locations".into(), Value::Null);
    }
    json!({ "jobId": obj["id"].clone(), "job": job, "company": company })
}

fn dealls_listed() -> Vec<Value> {
    vec![
        json!({
            "id": "6ac761de4595b300124c72f9",
            "slug": "data-entry-86",
            "role": "Data Entry",
            "employmentTypes": ["fullTime"],
            "workplaceType": "onSite",
            "publishedAt": "2026-12-16T09:00:00.000Z",
            "status": "active",
            "salaryType": "paid",
            "salaryRange": { "start": 5000000, "end": 6000000 },
            "country": { "name": "Indonesia", "id": 102 },
            "city": { "name": "Jakarta Selatan", "id": 158 },
            "companyId": "677b8480ec759900123d97a9",
            "company": {
                "name": "PT Contoh",
                "id": "677b8480ec759900123d97a9",
                "sector": "Financial Investment",
                "slug": "pt-contoh",
                "verified": true
            }
        }),
        json!({
            "id": "6b236befdf19cf001229ba0b",
            "slug": "graphic-design-intern-2",
            "role": "Graphic Design Intern",
            "employmentTypes": ["internship"],
            "workplaceType": "remote",
            "publishedAt": "2026-12-16T10:00:00.000Z",
            "status": "active",
            "salaryType": "paid",
            "salaryRange": { "start": 1100000, "end": 1200000 },
            "country": { "name": "Indonesia", "id": 102 },
            "city": { "name": "Indonesia", "id": 49181 },
            "companyId": "677b8480ec759900123d97b0",
            "company": {
                "name": "PT Contoh Media",
                "id": "677b8480ec759900123d97b0",
                "sector": "Digital, Tech, Content, Media, Creative",
                "slug": "pt-contoh-media",
                "verified": true
            }
        }),
    ]
}

fn dealls_detail(index: usize) -> Value {
    let listed = dealls_listed();
    let mut job = listed[index].clone();
    let (description, responsibilities, requirements, external, location, category, subcategory) =
        if index == 0 {
            (
                Value::Null,
                json!("<ul><li>Input records.</li></ul>"),
                json!("<ul><li>Know Excel.</li></ul>"),
                Value::Null,
                json!({
                    "country": { "name": "Indonesia", "id": 102 },
                    "city": { "name": "Jakarta Selatan", "id": 158 }
                }),
                "Admin & Office Operations",
                "Documentation & Data Administration",
            )
        } else {
            (
                json!("<p>Design social posts.</p>"),
                json!("<ul><li>Make visuals.</li></ul>"),
                json!("<ul><li>Know Figma.</li></ul>"),
                json!("https://careers.example/design-intern"),
                Value::Null,
                "Art, Media & Communications",
                "Visual Art, Design & Creative",
            )
        };
    let obj = job.as_object_mut().unwrap();
    obj.insert("closed".into(), json!(false));
    obj.insert("description".into(), description);
    obj.insert("responsibilities".into(), responsibilities);
    obj.insert("requirements".into(), requirements);
    obj.insert("externalPlatformApplyUrl".into(), external);
    obj.insert("location".into(), location);
    obj.insert("jobRoleCategory".into(), json!({ "name": category }));
    obj.insert("jobRoleSubCategory".into(), json!({ "name": subcategory }));
    obj.insert(
        "company".into(),
        json!({
            "name": obj["company"]["name"].clone(),
            "slug": obj["company"]["slug"].clone(),
            "description": "<p>Company profile.</p>",
            "superAdminEmail": "secret@example.com"
        }),
    );
    obj.insert(
        "stats".into(),
        json!({ "viewCount": 12674, "applicantCount": 4652 }),
    );
    json!({ "code": 200, "data": { "result": job } })
}

fn glints_sitemap_index() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?><sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
<sitemap><loc>https://glints.com/sitemap_job_id_2.xml</loc></sitemap>
<sitemap><loc>https://glints.com/sitemap_sourced_job_id_1.xml</loc></sitemap>
<sitemap><loc>https://glints.com/sitemap_job_id_1.xml</loc></sitemap>
</sitemapindex>"#
        .to_string()
}

fn glints_sitemap_file() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
<url><loc>https://glints.com/id/opportunities/jobs/driver/c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f</loc></url>
<url><loc>https://glints.com/id/en/opportunities/jobs/driver/c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f</loc></url>
<url><loc>https://glints.com/id/opportunities/jobs/closed/bad00000-0000-4000-8000-000000000000</loc></url>
</urlset>"#
        .to_string()
}

fn glints_recent() -> Value {
    json!({
        "data": {
            "b0": { "jobsInPage": [
                { "id": "c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f", "updatedAt": "2026-12-16T09:00:00Z" }
            ] },
            "b1": { "jobsInPage": [
                { "id": "e242311c-f3c3-4095-bee8-b172465032a9", "updatedAt": "2026-12-16T10:00:00Z" }
            ] }
        }
    })
}

fn glints_description(text: &str) -> String {
    json!({
        "blocks": [
            { "type": "unstyled", "text": text, "depth": 0 },
            { "type": "unordered-list-item", "text": "Follow the schedule.", "depth": 0 }
        ],
        "entityMap": {}
    })
    .to_string()
}

fn glints_detail(index: usize) -> Value {
    let mut job = json!({
        "id": "c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f",
        "title": "Driver",
        "status": "OPEN",
        "type": "FULL_TIME",
        "workArrangementOption": "ONSITE",
        "isRemote": false,
        "shouldShowSalary": true,
        "salaries": [{
            "CurrencyCode": "IDR",
            "salaryMode": "MONTH",
            "salaryType": "BASIC",
            "minAmount": 5000000,
            "maxAmount": 6000000
        }],
        "descriptionJsonString": glints_description("Drive the directors."),
        "createdAt": "2026-12-16T09:00:00Z",
        "updatedAt": "2026-12-16T09:00:00Z",
        "expiryDate": "2027-01-17",
        "minYearsOfExperience": 1,
        "maxYearsOfExperience": 3,
        "country": { "code": "ID", "name": "Indonesia" },
        "location": {
            "name": "Cilandak",
            "formattedName": "Cilandak",
            "level": 4,
            "countryCode": "ID",
            "parents": [
                { "name": "Jakarta Selatan", "formattedName": "Jakarta Selatan", "level": 3 },
                { "name": "DKI Jakarta", "formattedName": "DKI Jakarta", "level": 2 },
                { "name": "Indonesia", "formattedName": "Indonesia", "level": 1 }
            ]
        },
        "skills": [{ "mustHave": true, "skill": { "name": "Driving" } }],
        "company": { "id": "ed9814cf-3e1d-4c8a-b02d-ae365293e0c6", "name": "PT Contoh", "status": "VERIFIED" },
        "hierarchicalJobCategory": {
            "name": "Taxi Driver",
            "level": 3,
            "parents": [
                { "name": "Supply Chain, Logistics & Transportation", "level": 1 },
                { "name": "Transportation", "level": 2 }
            ]
        },
        "jobSource": "EMPLOYER",
        "source": "NATIVE",
        "externalApplyURL": null
    });
    if index == 1 {
        let obj = job.as_object_mut().unwrap();
        obj.insert("id".into(), json!("e242311c-f3c3-4095-bee8-b172465032a9"));
        obj.insert("title".into(), json!("Teknisi"));
        obj.insert("updatedAt".into(), json!("2026-12-16T10:00:00Z"));
        obj.insert("type".into(), json!("CONTRACT"));
        obj.insert("workArrangementOption".into(), json!("REMOTE"));
        obj.insert("isRemote".into(), json!(true));
        obj.insert("shouldShowSalary".into(), json!(false));
        obj.insert("salaries".into(), Value::Null);
        obj.insert(
            "descriptionJsonString".into(),
            json!(glints_description("Repair machines.")),
        );
        obj.insert(
            "externalApplyURL".into(),
            json!("https://careers.example/teknisi"),
        );
        obj.insert(
            "company".into(),
            json!({ "id": "05054baa-41f3-4a7b-ab40-927a0e10e247", "name": "PT Contoh Media", "status": "VERIFIED" }),
        );
    }
    if index == 2 {
        job.as_object_mut()
            .unwrap()
            .insert("status".into(), json!("CLOSED"));
    }
    json!({ "code": "OK", "data": job })
}

struct Home {
    dir: PathBuf,
    base: String,
}

impl Home {
    fn new(name: &str, stub: &Stub) -> Self {
        let dir = std::env::temp_dir().join(format!("loker-e2e-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Home {
            dir,
            base: stub.base.clone(),
        }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loker"));
        c.args(args)
            .env("LOKER_HOME", &self.dir)
            .env("LOKER_FETCH_BASE", &self.base)
            .env("OPENROUTER_API_KEY", "test-key")
            .env("EXA_API_KEY", "test-key")
            .env("PARALLEL_API_KEY", "test-key")
            .env("RUST_LOG", "error");
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "loker {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn ingest(&self, source: &str) -> Value {
        let mut args = vec!["ingest", source, "--json"];
        if source == "himalayas" {
            args.extend(["--country", "ID", "--pages", "1"]);
        }
        self.json(&args)
    }

    fn clusters(&self) -> BTreeSet<Vec<String>> {
        let r = self.json(&["search", "--limit", "100", "--json"]);
        r["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| {
                let mut v: Vec<String> = j["sources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| {
                        format!(
                            "{} {}",
                            s["source"].as_str().unwrap(),
                            s["url"].as_str().unwrap()
                        )
                    })
                    .collect();
                v.sort();
                v
            })
            .collect()
    }

    fn mcp_call(&self, tool: &str, arguments: Value) -> Value {
        let mut child = self
            .cmd(&["mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut send = |m: Value| writeln!(stdin, "{m}").unwrap();
        let mut recv = |id: u64| loop {
            let mut line = String::new();
            assert!(
                stdout.read_line(&mut line).unwrap() > 0,
                "mcp server closed"
            );
            let m: Value = serde_json::from_str(&line).unwrap();
            if m["id"] == id {
                return m;
            }
        };
        send(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "e2e", "version": "0"}}}),
        );
        recv(1);
        send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": tool, "arguments": arguments}}));
        let result = recv(2)["result"].clone();
        drop(stdin);
        let _ = child.wait();
        result
    }
}

const ORDER: [&str; 7] = [
    "himalayas",
    "greenhouse:acme",
    "ashby:globex",
    "lever:initech",
    "jobicy",
    "remoteok",
    "weworkremotely",
];

#[test]
fn pipeline_end_to_end() {
    let stub = stub();
    let home = Home::new("forward", &stub);

    let r = home.json(&["search", "engineer", "--json"]);
    assert!(
        r["notice"].as_str().unwrap().contains("loker ingest --all"),
        "before any ingest, a search says why it is empty: {r:#}"
    );

    let first: Vec<Value> = ORDER.iter().map(|s| home.ingest(s)).collect();
    let new: u64 = first.iter().map(|s| s["new"].as_u64().unwrap()).sum();
    let skipped: u64 = first.iter().map(|s| s["skipped"].as_u64().unwrap()).sum();
    assert_eq!((new, skipped), (11, 0), "{first:#?}");
    let clusters = home.clusters();
    assert_eq!(
        clusters.len(),
        8,
        "11 listings, 3 cross-source merges: {clusters:#?}"
    );
    assert!(
        clusters.iter().any(|c| c.len() == 2
            && c[0].starts_with("jobicy")
            && c[1].starts_with("lever:initech")),
        "Jobicy's and Lever's Writer are one job"
    );
    assert!(clusters.iter().any(|c| c.len() == 2
        && c[0].starts_with("greenhouse:acme")
        && c[1].starts_with("himalayas")));
    assert!(
        clusters.iter().any(|c| c.len() == 2
            && c[0].starts_with("ashby:globex")
            && c[1].starts_with("remoteok"))
    );

    for (s, stats) in ORDER.iter().zip(ORDER.iter().map(|s| home.ingest(s))) {
        assert_eq!(
            (stats["new"].as_u64(), stats["updated"].as_u64()),
            (Some(0), Some(0)),
            "{s}: re-running changes nothing: {stats}"
        );
    }

    let all = home.json(&["search", "--limit", "100", "--json"]);
    assert!(
        !all.to_string().contains("companyLogo"),
        "without company_logos in config.toml no logo is stored or shown: {all:#}"
    );

    let reverse = Home::new("reverse", &stub);
    for s in ORDER.iter().rev() {
        reverse.ingest(s);
    }
    assert_eq!(
        reverse.clusters(),
        clusters,
        "dedup must not depend on ingest order"
    );

    let r = home.json(&[
        "search",
        "backend",
        "--country",
        "ID",
        "--tz",
        "7",
        "--json",
    ]);
    let job = &r["jobs"][0];
    assert_eq!(
        job["url"], "https://job-boards.greenhouse.io/acme/jobs/101?gh_src=x",
        "the merged job takes the employer board's link"
    );
    assert_eq!(
        job["eligibility"]["scope"], "worldwide",
        "and the confident eligibility"
    );
    assert_eq!(job["eligible"]["kind"], "yes");

    let r = home.json(&["search", "analyst", "--country", "DE", "--json"]);
    assert_eq!(
        r["jobs"][0]["eligible"]["kind"], "maybe",
        "Greenhouse lists countries without saying remote: maybe inside them: {r:#}"
    );
    let r = home.json(&["search", "analyst", "--country", "ID", "--json"]);
    assert_eq!(r["count"], 0, "and dropped (no) elsewhere: {r:#}");

    let mcp = home.mcp_call("search_jobs", json!({"q": "writer office"}));
    let found: Vec<(&str, bool)> = mcp["structuredContent"]["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| (j["title"].as_str().unwrap(), j["partial"] == true))
        .collect();
    assert!(
        found.contains(&("Writer", true)) && found.contains(&("Office Manager", true)),
        "no job has both words: jobs with either come back, marked partial: {found:?}"
    );
    let cli = home.json(&["search", "writer", "office", "--json"]);
    assert_eq!(mcp["structuredContent"], cli, "CLI and MCP differ");

    let cli = home.json(&["roles", "--json"]);
    assert_eq!(
        home.mcp_call("list_roles", json!({}))["structuredContent"],
        cli,
        "roles: CLI and MCP differ"
    );
    let r = home.json(&["search", "--role", "infrastructure", "--compact", "--json"]);
    assert!(
        r["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["title"] == "Site Reliability Engineer" && j["roles"][0] == "infrastructure"),
        "the WWR job's title places it: {r:#}"
    );

    let r = home.json(&["search", "reliability", "--country", "ID", "--json"]);
    let job = &r["jobs"][0];
    assert_eq!(
        (&job["company"], &job["title"], &job["eligible"]["kind"]),
        (
            &json!("Initrode"),
            &json!("Site Reliability Engineer"),
            &json!("yes")
        ),
        "WWR: \"Company: Role\" splits, and its region is who may apply: {r:#}"
    );

    let r = home.json(&["search", "office", "--json"]);
    let job = &r["jobs"][0];
    assert_eq!(job["eligibility"]["scope"], "onsite");
    assert_eq!(
        job["eligibility"]["countries"],
        json!(["US"]),
        "Lever: an on-site job takes the posting's country"
    );
    assert_eq!(
        job["pay"]["usdMonthMin"], 5000,
        "Lever: a yearly salary becomes USD per month"
    );

    let r = home.json(&["search", "frontend", "--json"]);
    let pay = &r["jobs"][0]["pay"];
    assert_eq!(
        (&pay["base"], &pay["extras"], &pay["raw"]),
        (
            &json!([{ "min": 100000.0, "max": 130000.0, "currency": "USD", "period": "year" }]),
            &json!([{ "kind": "equity" }]),
            &json!("$100K – $130K • Offers Equity")
        ),
        "Ashby: pay from its components; the employer's wins over Remote OK's: {r:#}"
    );
    assert_eq!(
        r["jobs"][0]["visa"]["sponsorship"], "not_offered",
        "visa sponsorship is read from the description: {r:#}"
    );
    assert_eq!(
        r["jobs"][0]["employmentType"], "full_time",
        "Ashby: employmentType \"FullTime\" reads as full_time: {r:#}"
    );

    let r = home.json(&["search", "designer", "--json"]);
    let job = &r["jobs"][0];
    assert_eq!(
        job["title"], "Designer & Illustrator",
        "the stub's messy title goes through normalize::tidy"
    );
    assert_eq!(job["company"], "Other");
    assert_eq!(
        job["url"],
        "https://himalayas.app/companies/other/jobs/designer"
    );

    let args = [
        "search",
        "engineer",
        "--country",
        "Indonesia",
        "--tz",
        "7",
        "--json",
    ];
    let cli = home.json(&args);
    let mcp = home.mcp_call(
        "search_jobs",
        json!({"q": "engineer", "country": "Indonesia", "tz": 7}),
    );
    assert_eq!(mcp["isError"], false);
    assert_eq!(
        mcp["structuredContent"], cli,
        "CLI --json and MCP structured content differ"
    );
    let bad = home.mcp_call("search_jobs", json!({"country": "Narnia"}));
    assert_eq!(bad["isError"], true);

    let browse = json!({"country": "ID", "tz": 7, "minVerdict": "yes", "view": "compact"});
    let compact = home.mcp_call("search_jobs", browse.clone())["structuredContent"].clone();
    let cli = home.json(&[
        "search",
        "--country",
        "ID",
        "--tz",
        "7",
        "--min-verdict",
        "yes",
        "--compact",
        "--json",
    ]);
    assert_eq!(compact, cli, "compact search: CLI and MCP differ");
    let hits = compact["jobs"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert!(
        hits.iter().all(|h| h["eligible"]["kind"] == "yes"),
        "{compact:#}"
    );
    assert!(
        hits.iter()
            .all(|h| h.get("techTags").is_none() && h.get("sources").is_none())
    );
    let full = home.json(&[
        "search",
        "--country",
        "ID",
        "--tz",
        "7",
        "--min-verdict",
        "yes",
        "--json",
    ]);
    let (c, f) = (compact.to_string().len(), full.to_string().len());
    assert!(
        c * 2 < f,
        "compact ({c} bytes) should be well under half of full ({f})"
    );

    let ids: Vec<Value> = hits.iter().map(|h| h["id"].clone()).collect();
    let mut ask = ids.clone();
    ask.push(json!("j_nope"));
    let got = home.mcp_call("get_jobs", json!({"ids": ask, "country": "ID", "tz": 7}))["structuredContent"].clone();
    let got_ids: Vec<Value> = got["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["id"].clone())
        .collect();
    assert_eq!(got_ids, ids, "get_jobs returns the picks in order");
    assert_eq!(got["missing"], json!(["j_nope"]));
    assert!(got["jobs"][0]["eligibility"]["confidence"].is_number());
    let mut args = vec!["get".to_string()];
    args.extend(ids.iter().map(|i| i.as_str().unwrap().to_string()));
    args.extend(["j_nope", "--country", "ID", "--tz", "7", "--json"].map(String::from));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    assert_eq!(home.json(&args), got, "get_jobs: CLI and MCP differ");

    let bad = home.mcp_call("search_jobs", json!({"minVerdict": "yes"}));
    assert_eq!(bad["isError"], true, "a verdict filter needs a viewer");

    stub.shrink.store(true, Ordering::SeqCst);
    let st = home.ingest("ashby:globex");
    assert_eq!(
        (st["closed"].as_u64(), st["held"].as_u64()),
        (Some(1), Some(0)),
        "a complete board that stops listing a job closes it: {st}"
    );
    assert_eq!(home.clusters().len(), clusters.len() - 1);
    stub.shrink.store(false, Ordering::SeqCst);
    let st = home.ingest("ashby:globex");
    assert_eq!(
        st["reopened"].as_u64(),
        Some(1),
        "listing it again reopens it: {st}"
    );
    assert_eq!(home.clusters(), clusters);
}

#[test]
fn ycombinator_reads_the_sitemap_then_each_company_page() {
    let stub = stub();
    let home = Home::new("yc", &stub);
    let st = home.ingest("ycombinator");
    assert_eq!(st["new"].as_u64(), Some(3), "{st}");
    assert_eq!(st["skipped"].as_u64(), Some(0), "{st}");

    let served = stub.log.lock().unwrap().clone();
    assert_eq!(
        served,
        [
            "/jobs/sitemap.xml",
            "/companies/acme/jobs",
            "/companies/globex/jobs"
        ],
        "the sitemap first, then one page per company it named"
    );

    let again = home.ingest("ycombinator");
    assert_eq!(
        (again["updated"].as_u64(), again["unchanged"].as_u64()),
        (Some(0), Some(3)),
        "the same board again changes nothing, though its dates are ages: {again}"
    );

    let found = home.json(&["search", "--limit", "10", "--json"]);
    let jobs = found["jobs"].as_array().unwrap();
    let sre = jobs
        .iter()
        .find(|j| j["title"] == "Site Reliability Engineer")
        .expect("the SRE posting");
    assert_eq!(sre["company"], "Acme");
    assert_eq!(
        sre["url"],
        "https://www.ycombinator.com/companies/acme/jobs/abc-sre"
    );
    assert_eq!(sre["visa"]["sponsorship"], "offered");
    assert_eq!(sre["pay"]["base"][0]["min"], 180000.0);
    assert_eq!(sre["pay"]["base"][0]["max"], 210000.0);
    assert_eq!(sre["pay"]["base"][0]["currency"], "USD");

    let platform = jobs
        .iter()
        .find(|j| j["title"] == "Platform Engineer")
        .expect("the platform posting");
    assert!(
        platform["pay"].is_null(),
        "the board's \"$1\" placeholder is not pay: {platform:#}"
    );
    assert!(
        platform["visa"].is_null(),
        "\"not required\" says nothing about sponsorship: {platform:#}"
    );

    let ok = home.run(&["verify", "ycombinator", "--json"]);
    let report: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert!(ok.status.success(), "{report:#}");
    assert_eq!(report["sources"][0]["status"], "pass");
}

#[test]
fn verify_passes_healthy_sources_and_fails_broken_ones() {
    let stub = stub();
    let home = Home::new("verify", &stub);
    for s in ORDER {
        home.ingest(s);
    }
    let ok = home.run(&["verify", "--json"]);
    let report: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert!(ok.status.success(), "{report:#}");
    assert_eq!(report["ok"], true);
    assert_eq!(report["sources"].as_array().unwrap().len(), ORDER.len());

    let broken = home.run(&["verify", "greenhouse:broken", "--json"]);
    let report: Value = serde_json::from_slice(&broken.stdout).unwrap();
    assert!(
        !broken.status.success(),
        "a failing source must fail the command"
    );
    assert_eq!(report["sources"][0]["status"], "fail");
    assert_eq!(report["sources"][0]["checks"][0]["name"], "fetch");
}

#[test]
fn contract_schemas_match_committed_v1() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schema/v1");
    let mut drift = Vec::new();
    for (name, schema) in loker::contract_schemas() {
        let committed: Option<Value> = std::fs::read_to_string(dir.join(name))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        if committed.as_ref() != Some(&schema) {
            drift.push(name);
        }
    }
    assert!(
        drift.is_empty(),
        "the v1 contract changed: {drift:?}. If the change is additive, run \
         `cargo run -- schema --out schema/v1` and commit; if not, it needs a new contract version."
    );
}

#[tokio::test]
async fn a_read_only_app_needs_only_the_database() {
    let stub = stub();
    let home = Home::new("read-only", &stub);
    home.ingest("jobicy");
    home.ingest("remoteok");
    let cli = home.json(&["search", "--json"]);
    let cli_stats = home.json(&["stats", "--json"]);

    let app = loker::App::open_read_only(&home.dir.join("loker.db"), 2)
        .await
        .unwrap();
    assert!(app.config().unwrap().is_none());
    let r = app
        .search_jobs(loker_core::api::SearchParams::default())
        .await
        .unwrap();
    assert_eq!(Value::from(r.total), cli["total"]);
    assert_eq!(
        Value::from(app.stats().await.unwrap().total),
        cli_stats["total"]
    );
    assert!(!app.list_roles().roles.is_empty());
    let first = cli["jobs"][0]["id"].as_str().unwrap();
    let got = app
        .get_jobs(loker_core::api::GetJobsParams {
            ids: vec![first.to_string()],
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(got.jobs.len(), 1);
    assert_eq!(
        app.job_status(first).await.unwrap(),
        loker_core::store::JobStatus::Live
    );
    assert_eq!(
        app.job_status("j_0000000000").await.unwrap(),
        loker_core::store::JobStatus::Unknown
    );
    let writer = cli["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["title"] == "Writer")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    assert_eq!(
        app.job_description(writer).await.unwrap().as_deref(),
        Some("Words.")
    );
    assert_eq!(app.live_source_count().await.unwrap(), 2);
    let version = app.data_version().await.unwrap();
    assert!(version.is_some());
    home.ingest("jobicy");
    assert!(app.data_version().await.unwrap() > version);
    app.close().await;
}

#[test]
fn an_ashby_slug_keeps_its_spaces_and_case() {
    let stub = stub();
    let home = Home::new("ashby-space", &stub);
    let r = home.ingest("ashby:Hippocratic AI");
    assert!(r["new"].as_u64().unwrap() > 0, "{r:#}");
    let bad = home.run(&["ingest", "ashby:a/b", "--json"]);
    assert!(!bad.status.success(), "a slash is never part of a slug");
}

#[test]
fn recruitee_and_smartrecruiters_boards_are_read() {
    let stub = stub();
    let home = Home::new("recruitee-sr", &stub);
    let r = home.ingest("recruitee:Umbrella");
    assert_eq!(r["new"], 2, "{r:#}");
    let jobs = home.json(&["search", "platform", "--json"]);
    let job = &jobs["jobs"][0];
    assert_eq!(job["company"], "Umbrella", "{job:#}");
    assert_eq!(
        job["eligibility"]["countries"],
        json!(["DE", "PT"]),
        "{job:#}"
    );
    assert_eq!(job["pay"]["base"][0]["currency"], "EUR", "{job:#}");
    assert_eq!(job["seniority"], "mid", "{job:#}");

    let details = || {
        stub.log
            .lock()
            .unwrap()
            .iter()
            .filter(|t| t.starts_with("/v1/companies/Initrode/postings/"))
            .count()
    };
    let r = home.ingest("smartrecruiters:Initrode");
    assert_eq!((r["new"].as_u64(), details()), (Some(2), 2), "{r:#}");
    let jobs = home.json(&["search", "reliability", "--json"]);
    let job = &jobs["jobs"][0];
    assert_eq!(job["company"], "Initrode Group", "{job:#}");
    assert_eq!(job["eligibility"]["countries"], json!(["PL"]), "{job:#}");
    assert_eq!(job["experience"]["minYears"], 5, "{job:#}");

    let r = home.ingest("smartrecruiters:Initrode");
    assert_eq!(
        (r["unchanged"].as_u64(), details()),
        (Some(2), 2),
        "an unchanged posting's description is not asked for again: {r:#}"
    );
    stub.shrink.store(true, Ordering::SeqCst);
    let r = home.ingest("smartrecruiters:Initrode");
    assert_eq!(
        r["closed"], 1,
        "a posting gone from the list is closed: {r:#}"
    );
}

#[test]
fn a_host_that_asks_to_slow_down_is_paused_then_asked_again() {
    let stub = stub();
    let home = Home::new("throttled", &stub);
    let started = std::time::Instant::now();
    let r = home.ingest("greenhouse:throttled");
    assert!(r["new"].as_u64().unwrap() > 0, "{r:#}");
    assert!(started.elapsed() >= std::time::Duration::from_secs(1));
    let asked = stub
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|t| t.starts_with("/v1/boards/throttled/jobs"))
        .count();
    assert_eq!(asked, 2);
}

#[test]
fn discover_checks_each_board_once_and_asks_again_when_unanswered() {
    let stub = stub();
    let home = Home::new("discover", &stub);
    std::fs::create_dir_all(&home.dir).unwrap();
    let list = home.dir.join("boards.txt");
    std::fs::write(
        &list,
        "https://jobs.ashbyhq.com/GLOBEX/a-1\n\
         ashby:globex\n\
         https://boards.greenhouse.io/embed/job_app?for=acme\n\
         greenhouse:broken\n\
         greenhouse:acmereferrals\n\
         lever:initech\n\
         https://apply.workable.com/Wonka/j/AB12CD34EF/\n\
         ashby:nobody\n\
         https://example.com/careers\n\
         https://jobs.hooli.example/openings?gh_jid=7\n\
         https://jobs.hooli.example/openings?gh_jid=8\n\
         https://www.initrode.example/careers?gh_jid=5\n\n",
    )
    .unwrap();
    let args = ["discover", "--from", list.to_str().unwrap(), "--json"];
    let r = home.json(&args);
    assert_eq!(r["finder"], "file:boards.txt");
    assert_eq!(
        (&r["found"], &r["new"], &r["unreadable"]),
        (&json!(8), &json!(8), &json!(2)),
        "one board under two spellings counts once, and a Greenhouse job on a company's \
         site names its board when Greenhouse has that job: {r:#}"
    );
    assert_eq!(
        r["checked"],
        json!({ "live": 4, "empty": 1, "missing": 1, "private": 1, "unchecked": 0, "failed": 1 }),
        "a referrals-only board has jobs, but not for the public"
    );
    let mut asked: Vec<String> = stub
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|t| t.contains("/jobs/") && (t.contains("hooli") || t.contains("initrode")))
        .cloned()
        .collect();
    asked.sort();
    assert_eq!(
        asked,
        ["/v1/boards/hooli/jobs/7", "/v1/boards/initrode/jobs/5"],
        "one confirmed job settles its site; a site whose guesses miss is asked once per guess"
    );

    let again = home.json(&args);
    assert_eq!(again["new"], 0);
    assert_eq!(
        again["checked"],
        json!({ "live": 0, "empty": 0, "missing": 0, "private": 0, "unchecked": 0, "failed": 1 }),
        "only the board that got no answer is asked again"
    );
    assert_eq!(
        again["boards"],
        json!({ "live": 4, "empty": 1, "missing": 1, "private": 1, "unchecked": 1, "failed": 1 })
    );
}

#[test]
fn discover_reads_the_newest_common_crawl_once() {
    let stub = stub();
    let home = Home::new("commoncrawl", &stub);
    let r = home.json(&["discover", "--json"]);
    assert_eq!(r["finder"], "commoncrawl:CC-MAIN-2026-43");
    assert_eq!(
        (&r["found"], &r["unreadable"]),
        (&json!(4), &json!(1)),
        "{r:#}"
    );
    assert_eq!(
        r["checked"],
        json!({ "live": 3, "empty": 1, "missing": 0, "private": 0, "unchecked": 0, "failed": 0 })
    );
    assert!(
        !stub
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.contains("cdx-00002")),
        "a block that can't hold a board host is never read"
    );
    let again = home.json(&["discover", "--json"]);
    assert_eq!(
        (&again["skipped"], &again["found"]),
        (&json!(true), &json!(0))
    );
}

#[test]
fn discover_asks_a_search_engine_for_board_pages() {
    let stub = stub();
    let home = Home::new("websearch", &stub);
    let args = [
        "discover", "--from", "exa", "--query", "robotics", "--query", "fintech", "--json",
    ];
    let r = home.json(&args);
    assert_eq!(r["finder"], "exa");
    assert_eq!(
        (&r["found"], &r["unreadable"]),
        (&json!(2), &json!(14)),
        "a board named by a job page and its own page counts once: {r:#}"
    );
    assert!(
        (r["costUsd"].as_f64().unwrap() - 14.0 * 0.097).abs() < 1e-9,
        "{r:#}"
    );
    assert_eq!(r["checked"]["live"], 2);
    let excluded = |i: usize, field: &str| {
        let bodies = stub.bodies.lock().unwrap();
        let sent = bodies[i]
            .pointer(field)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        sent.iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let sent = |i: usize, field: &str| stub.bodies.lock().unwrap()[i].pointer(field).cloned();
    assert_eq!(
        (0..7)
            .map(|i| (
                sent(i, "/includeDomains/0").unwrap(),
                sent(i, "/numResults").unwrap()
            ))
            .collect::<Vec<_>>(),
        [
            (json!("jobs.ashbyhq.com"), json!(16)),
            (json!("breezy.hr"), json!(14)),
            (json!("boards.greenhouse.io"), json!(14)),
            (json!("jobs.lever.co"), json!(14)),
            (json!("recruitee.com"), json!(14)),
            (json!("jobs.smartrecruiters.com"), json!(14)),
            (json!("apply.workable.com"), json!(14)),
        ],
        "a query is one search per ATS, sharing 100 results"
    );
    assert!(excluded(0, "/excludeDomains").is_empty());
    assert!(
        excluded(9, "/excludeDomains").contains(&"job-boards.greenhouse.io/acme".to_string()),
        "a query leaves out what the one before it found"
    );

    let r = home.json(&args);
    assert_eq!(
        (&r["skipped"], &r["search"]),
        (
            &json!(true),
            &json!({ "run": 0, "skipped": 2, "excluded": 0 })
        ),
        "a query sent before isn't paid for again"
    );

    let r = home.json(&["discover", "--from", "parallel", "--json"]);
    assert_eq!((&r["found"], &r["new"]), (&json!(1), &json!(1)), "{r:#}");
    assert_eq!(
        r["search"],
        json!({ "run": 12, "skipped": 0, "excluded": 2 }),
        "boards Exa returned are left out of Parallel's searches"
    );
    assert!(r.get("costUsd").is_none(), "Parallel states no cost");
    assert_eq!(
        excluded(16, "/advanced_settings/source_policy/exclude_domains"),
        ["job-boards.greenhouse.io/acme"],
        "each ATS's search leaves out that ATS's known boards"
    );
    let searches = |path: &str| {
        stub.log
            .lock()
            .unwrap()
            .iter()
            .filter(|t| *t == path)
            .count()
    };
    assert_eq!(
        (searches("/search"), searches("/v1/search")),
        (14, 84),
        "seven searches per query, a dozen queries by default"
    );
    home.json(&[
        "discover",
        "--from",
        "exa",
        "--query",
        " ROBOTICS ",
        "--again",
        "--json",
    ]);
    assert_eq!(searches("/search"), 21, "--again sends a query anew");

    let out = home
        .cmd(&["discover", "--from", "exa", "--query", "unseen", "--json"])
        .env_remove("EXA_API_KEY")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("EXA_API_KEY is not set"));
}

#[test]
fn ingest_all_takes_live_discovered_boards_not_already_listed() {
    let stub = stub();
    let home = Home::new("discovered", &stub);
    std::fs::create_dir_all(&home.dir).unwrap();
    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n\n[[sources]]\nid = \"greenhouse:acme\"\n\n[discovery]\ningest = true\n",
    )
    .unwrap();
    let list = home.dir.join("boards.txt");
    std::fs::write(
        &list,
        "https://jobs.ashbyhq.com/GLOBEX/a-1\n\
         https://boards.greenhouse.io/ACME\n\
         lever:initech\n",
    )
    .unwrap();
    home.json(&["discover", "--from", list.to_str().unwrap(), "--json"]);

    let report = home.json(&["ingest", "--all", "--json"]);
    let sources: Vec<&str> = report["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["source"].as_str().unwrap())
        .collect();
    assert_eq!(
        sources,
        ["greenhouse:acme", "ashby:globex"],
        "a listed board isn't fetched twice, an empty one not at all, and Ashby's spelling wins"
    );
    assert_eq!(report["ok"], true, "{report:#}");
    let r = home.json(&["search", "support", "--json"]);
    assert_eq!(
        r["jobs"][0]["company"], "Globex Corporation",
        "the name on the board's own page replaces Ashby's slug"
    );
}

#[test]
fn a_discovered_board_that_disappears_is_fetched_no_more() {
    let stub = stub();
    let home = Home::new("fading", &stub);
    std::fs::create_dir_all(&home.dir).unwrap();
    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n\n[[sources]]\nid = \"greenhouse:acme\"\n\n[discovery]\ningest = true\n",
    )
    .unwrap();
    let list = home.dir.join("boards.txt");
    std::fs::write(&list, "ashby:fading\n").unwrap();
    let found = home.json(&["discover", "--from", list.to_str().unwrap(), "--json"]);
    assert_eq!(found["checked"]["live"], 1, "{found:#}");

    let sources = |report: &Value| -> Vec<String> {
        report["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["source"].as_str().unwrap().to_string())
            .collect()
    };
    let out = home.run(&["ingest", "--all", "--json"]);
    let first: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(sources(&first), ["greenhouse:acme", "ashby:fading"]);
    assert_eq!(first["ok"], false, "the board is gone: {first:#}");

    let second = home.json(&["ingest", "--all", "--json"]);
    assert_eq!(
        (sources(&second), &second["ok"]),
        (vec!["greenhouse:acme".to_string()], &json!(true)),
        "a 404 from ingest marks the board missing"
    );
}

#[test]
fn every_source_is_named_in_the_schema_and_the_help() {
    let schemas = loker::contract_schemas();
    let ingest = &schemas
        .iter()
        .find(|(name, _)| *name == "ingest_params.json")
        .expect("ingest_params schema")
        .1;
    let described = ingest["properties"]["source"]["description"]
        .as_str()
        .unwrap();
    let help = Command::new(env!("CARGO_BIN_EXE_loker"))
        .args(["ingest", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let missing: Vec<_> = loker_sources::SOURCES
        .iter()
        .filter(|s| !described.contains(*s) || !help.contains(*s))
        .collect();
    assert!(
        missing.is_empty(),
        "sources missing from IngestParams.source or `ingest --help`: {missing:?}"
    );
    let company = ingest["properties"]["company"]["description"]
        .as_str()
        .unwrap();
    assert!(
        !company.contains("greenhouse:"),
        "IngestParams.company should apply to any employer board, not hardcode a subset"
    );
}

fn help_of(path: &[&str]) -> Option<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_loker"))
        .args(path)
        .arg("--help")
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap())
}

#[test]
fn the_skill_and_the_help_name_what_exists() {
    let discover = help_of(&["discover"]).unwrap().to_lowercase();
    let verify = help_of(&["verify"]).unwrap().to_lowercase();
    assert!(
        verify.contains("adapter invariants") && !discover.contains("adapter invariants"),
        "`verify --help` lost its description to another command"
    );
    for ats in loker_core::board::Ats::ALL {
        assert!(
            discover.contains(ats.as_str()),
            "`discover --help` leaves out {}",
            ats.as_str()
        );
    }

    let skill = Command::new(env!("CARGO_BIN_EXE_loker"))
        .args(["skill", "show"])
        .env("LOKER_HOME", "/nonexistent/loker-skill")
        .output()
        .unwrap();
    assert!(skill.status.success(), "`skill show` needs no home");
    let skill = String::from_utf8(skill.stdout).unwrap();
    assert!(skill.starts_with("---\nname: loker\n"));
    let mut commands = 0;
    for span in skill.split('`').skip(1).step_by(2) {
        let words: Vec<&str> = span.split_whitespace().collect();
        if words.first() != Some(&"loker") || words.get(1) == Some(&"help") {
            continue;
        }
        let path: Vec<&str> = words[1..]
            .iter()
            .copied()
            .take_while(|w| w.chars().all(|c| c.is_ascii_lowercase()))
            .collect();
        let help = help_of(&path).unwrap_or_else(|| panic!("the skill names `{span}`"));
        for flag in words.iter().filter(|w| w.starts_with("--")) {
            assert!(help.contains(flag), "the skill names `{span}`");
        }
        commands += usize::from(!path.is_empty());
    }
    assert!(commands >= 10, "the skill names {commands} commands");
}

#[test]
fn company_logos_show_once_config_turns_them_on() {
    let stub = stub();
    let home = Home::new("logos", &stub);
    std::fs::create_dir_all(&home.dir).unwrap();
    let config = |on: bool| {
        std::fs::write(
            home.dir.join("config.toml"),
            format!("version = 1\ncompany_logos = {on}\n"),
        )
        .unwrap()
    };
    config(false);
    for s in ["himalayas", "greenhouse:acme", "jobicy", "lever:initech"] {
        home.ingest(s);
    }
    let logos = |home: &Home| {
        let r = home.json(&["search", "--limit", "100", "--json"]);
        r["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|j| {
                Some((
                    j["title"].as_str()?.to_string(),
                    j.get("companyLogo")?.clone(),
                ))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(logos(&home), vec![]);

    config(true);
    let stats = home.ingest("himalayas");
    assert_eq!(
        (stats["updated"].as_u64(), stats["unchanged"].as_u64()),
        (Some(1), Some(1)),
        "only the listing with a logo changes: {stats}"
    );
    home.ingest("jobicy");
    let mut shown = logos(&home);
    shown.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        shown,
        vec![
            (
                "Backend Engineer".to_string(),
                json!("https://cdn-images.himalayas.app/acme.png")
            ),
            (
                "Writer".to_string(),
                json!("https://jobicy.com/data/initech.webp")
            ),
        ],
        "a merged job takes an aggregator's logo when the employer board has none"
    );
    let id = home.json(&["search", "writer", "--json"])["jobs"][0]["id"].clone();
    let mcp = home.mcp_call("get_jobs", json!({"ids": [id]}));
    assert_eq!(
        mcp["structuredContent"]["jobs"][0]["companyLogo"],
        "https://jobicy.com/data/initech.webp"
    );

    config(false);
    for s in ["himalayas", "jobicy"] {
        assert_eq!(
            home.ingest(s)["updated"],
            1,
            "{s}: off again drops the logo"
        );
    }
    assert_eq!(logos(&home), vec![]);
}

#[test]
fn config_drives_ingest_all_and_verify() {
    let stub = stub();
    let home = Home::new("config", &stub);
    std::fs::create_dir_all(&home.dir).unwrap();
    std::fs::write(
        home.dir.join("config.toml"),
        r#"
version = 1

[[sources]]
id = "himalayas"
country = "ID"
pages = 1

[[sources]]
id = "greenhouse:acme"
remote = true

[[sources]]
id = "ashby:globex"
company = "Globex"

[[sources]]
id = "greenhouse:broken"

[[sources]]
id = "jobicy"

[[sources]]
id = "remoteok"
enabled = false
"#,
    )
    .unwrap();

    let out = home.run(&["ingest", "--all", "--json"]);
    assert!(
        !out.status.success(),
        "a failed source must fail `ingest --all`"
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let sources: Vec<&str> = report["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["source"].as_str().unwrap())
        .collect();
    assert_eq!(
        sources,
        [
            "himalayas",
            "greenhouse:acme",
            "ashby:globex",
            "greenhouse:broken",
            "jobicy"
        ],
        "disabled sources are skipped"
    );
    let failed: Vec<&Value> = report["sources"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| !o["error"].is_null())
        .collect();
    assert_eq!(failed.len(), 1, "one broken source doesn't fail the others");
    assert_eq!(failed[0]["source"], "greenhouse:broken");

    let r = home.json(&["search", "analyst", "--country", "DE", "--json"]);
    assert_eq!(
        r["jobs"][0]["eligibility"]["scope"], "countries",
        "a remote board's countries are where you can work from: {r:#}"
    );
    assert_eq!(r["jobs"][0]["eligible"]["kind"], "yes", "{r:#}");

    let r = home.json(&["search", "support", "--json"]);
    assert_eq!(
        r["jobs"][0]["company"], "Globex",
        "the display name from config replaces Ashby's slug"
    );

    stub.log.lock().unwrap().clear();
    let out = home.run(&["verify", "--json"]);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!out.status.success());
    let checked: Vec<&str> = report["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["source"].as_str().unwrap())
        .collect();
    assert_eq!(
        checked,
        [
            "himalayas",
            "greenhouse:acme",
            "ashby:globex",
            "greenhouse:broken",
            "jobicy"
        ],
        "verify with no names checks the enabled config sources"
    );
    let served = stub.log.lock().unwrap().clone();
    assert!(
        served
            .iter()
            .any(|t| t.starts_with("/jobs/api/search?") && t.contains("country=ID")),
        "verify uses each source's config parameters, as ingest does: {served:?}"
    );
    assert!(
        !served.iter().any(|t| t.starts_with("/jobs/api?")),
        "{served:?}"
    );

    let out = home.run(&["doctor", "--json"]);
    assert!(!out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let status = |name: &str| {
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .map(|c| (c["status"].as_str().unwrap().to_string(), c["fix"].clone()))
            .unwrap()
    };
    assert_eq!(status("source greenhouse:broken").0, "fail", "{report:#}");
    assert_eq!(
        status("source greenhouse:broken").1,
        "loker verify greenhouse:broken"
    );
    assert_eq!(status("source jobicy").0, "pass", "{report:#}");
    assert_eq!(status("database").0, "pass", "{report:#}");
}

#[test]
fn a_model_classifies_roles_once_per_job() {
    let stub = stub();
    let home = Home::new("jev", &stub);
    for s in ORDER {
        home.ingest(s);
    }
    let without = home.run(&["roles", "enrich", "--json"]);
    assert!(!without.status.success(), "no [providers.jev] is an error");

    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n[providers.jev]\nmodel = \"test/jev\"\n",
    )
    .unwrap();
    let jobs = home.json(&["stats", "--json"])["total"].as_u64().unwrap();
    let r = home.json(&["roles", "enrich", "--json"]);
    assert_eq!(
        (
            r["asked"].as_u64(),
            r["answered"].as_u64(),
            r["failed"].as_u64()
        ),
        (Some(jobs), Some(jobs), Some(0)),
        "{r:#}"
    );

    let found = home.json(&["search", "--role", "data_engineering", "--json"]);
    assert_eq!(
        found["total"].as_u64(),
        Some(jobs),
        "the stub's answer (data_engineering, 0.9) wins over every title: {found:#}"
    );
    assert_eq!(found["jobs"][0]["role"]["method"], "model");

    let again = home.json(&["roles", "enrich", "--json"]);
    assert_eq!(
        again["asked"].as_u64(),
        Some(0),
        "answers are cached per job content: {again:#}"
    );
}

#[test]
fn the_local_model_classifies_roles_offline() {
    let stub = stub();
    let home = Home::new("local-roles", &stub);
    for s in ORDER {
        home.ingest(s);
    }
    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n[[sources]]\nid = \"jobicy\"\n[providers.local]\n",
    )
    .unwrap();
    let offline = |args: &[&str]| -> Value {
        let out = home
            .cmd(args)
            .env_remove("OPENROUTER_API_KEY")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "loker {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let jobs = home.json(&["stats", "--json"])["total"].as_u64().unwrap();
    let r = offline(&["ingest", "--all", "--json"])["roles"].clone();
    assert_eq!(r["model"], "local/tfidf-v1", "{r:#}");
    assert_eq!(
        (
            r["asked"].as_u64(),
            r["answered"].as_u64(),
            r["localAnswered"].as_u64(),
            r["costUsd"].as_f64()
        ),
        (Some(jobs), Some(jobs), Some(jobs), Some(0.0)),
        "{r:#}"
    );
    let found = home.json(&["search", "--role", "backend", "--json"]);
    assert_eq!(found["jobs"][0]["title"], "Backend Engineer", "{found:#}");
    assert_eq!(found["jobs"][0]["role"]["method"], "model");

    let again = offline(&["roles", "enrich", "--json"]);
    assert_eq!(again["asked"].as_u64(), Some(0), "{again:#}");
    assert!(
        stub.log
            .lock()
            .unwrap()
            .iter()
            .all(|t| t != "/api/alpha/decisions"),
        "the local model never calls Jev"
    );
}

#[test]
fn jev_is_asked_only_where_the_local_model_is_unsure() {
    let stub = stub();
    let home = Home::new("local-jev", &stub);
    for s in ORDER {
        home.ingest(s);
    }
    let jobs = home.json(&["stats", "--json"])["total"].as_u64().unwrap();
    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n[providers.local]\n",
    )
    .unwrap();
    home.json(&["roles", "enrich", "--json"]);
    let roles = || -> Vec<Value> {
        home.json(&["search", "--limit", "100", "--json"])["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| j["role"].clone())
            .collect()
    };
    let by = |roles: &[Value], model: &str| {
        roles
            .iter()
            .filter(|r| {
                r["evidence"]
                    .as_str()
                    .is_some_and(|e| e.starts_with(&format!("model: {model} ")))
            })
            .count() as u64
    };
    let local = roles();
    assert_eq!(by(&local, "local/tfidf-v1"), jobs, "{local:#?}");
    let unsure = local
        .iter()
        .filter(|r| r["confidence"].as_f64().unwrap() < 0.9)
        .count() as u64;
    assert!(0 < unsure && unsure < jobs, "{local:#?}");

    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n[providers.local]\n[providers.jev]\nmodel = \"test/jev\"\nescalate_below = 0.9\n",
    )
    .unwrap();
    let r = home.json(&["roles", "enrich", "--json"]);
    assert_eq!(
        (
            r["model"].as_str(),
            r["asked"].as_u64(),
            r["answered"].as_u64(),
            r["localKept"].as_u64(),
            r["localAnswered"].as_u64()
        ),
        (
            Some("test/jev"),
            Some(unsure),
            Some(unsure),
            Some(jobs - unsure),
            None
        ),
        "{r:#}"
    );
    let mixed = roles();
    assert_eq!(by(&mixed, "test/jev"), unsure, "{mixed:#?}");
    assert_eq!(by(&mixed, "local/tfidf-v1"), jobs - unsure, "{mixed:#?}");

    let again = home.json(&["roles", "enrich", "--json"]);
    assert_eq!(
        (again["asked"].as_u64(), again["localKept"].as_u64()),
        (Some(0), Some(jobs - unsure)),
        "local answers already given are not asked again, Jev's are kept: {again:#}"
    );
    assert_eq!(by(&roles(), "test/jev"), unsure);

    let all = home.json(&["roles", "enrich", "--all-jev", "--json"]);
    assert_eq!(
        (all["asked"].as_u64(), all["localKept"].as_u64()),
        (Some(jobs - unsure), None),
        "{all:#}"
    );
    assert_eq!(by(&roles(), "test/jev"), jobs);
}

#[test]
fn any_decisions_model_classifies_roles() {
    let stub = stub();
    let home = Home::new("decisions", &stub);
    for s in ORDER {
        home.ingest(s);
    }
    let jobs = home.json(&["stats", "--json"])["total"].as_u64().unwrap();
    let local = home.run(&["roles", "enrich", "--model", "local/tfidf-v1", "--json"]);
    assert!(!local.status.success(), "a local model is not a remote one");

    let once = home.json(&[
        "roles",
        "enrich",
        "--model",
        "test/once",
        "--limit",
        "1",
        "--json",
    ]);
    assert_eq!(
        (once["model"].as_str(), once["answered"].as_u64()),
        (Some("test/once"), Some(1)),
        "--model needs no config: {once:#}"
    );

    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n[providers.decisions]\nmodel = \"cloudflare/clef\"\npath = \"/api/beta/decisions\"\n",
    )
    .unwrap();
    let clef = home.json(&["roles", "enrich", "--json"]);
    let gemini = home.json(&[
        "roles",
        "enrich",
        "--model",
        "google/gemini-decision-1",
        "--all-remote",
        "--json",
    ]);
    for (r, model) in [
        (&clef, "cloudflare/clef"),
        (&gemini, "google/gemini-decision-1"),
    ] {
        assert_eq!(
            (
                r["model"].as_str(),
                r["asked"].as_u64(),
                r["answered"].as_u64()
            ),
            (Some(model), Some(jobs), Some(jobs)),
            "{r:#}"
        );
    }

    let posted: Vec<String> = stub
        .bodies
        .lock()
        .unwrap()
        .iter()
        .filter(|b| b.get("questions").is_some())
        .map(|b| b["model"].as_str().unwrap_or_default().to_string())
        .collect();
    let count = |model: &str| posted.iter().filter(|m| *m == model).count() as u64;
    assert_eq!(
        (
            count("test/once"),
            count("cloudflare/clef"),
            count("google/gemini-decision-1")
        ),
        (1, jobs, jobs)
    );
    let log = stub.log.lock().unwrap().clone();
    let hits = |path: &str| log.iter().filter(|t| *t == path).count() as u64;
    assert_eq!(
        (hits("/api/alpha/decisions"), hits("/api/beta/decisions")),
        (1, 2 * jobs),
        "--model keeps the configured path"
    );

    let found = home.json(&["search", "--limit", "100", "--json"]);
    assert!(
        found["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["role"]["evidence"]
                .as_str()
                .is_some_and(|e| e.starts_with("model: google/gemini-decision-1 "))),
        "{found:#}"
    );
}

fn workable_board_jobs() -> Vec<Value> {
    let job = |code: &str, title: &str, remote: bool, country: (&str, &str), city: &str| {
        json!({
            "title": title, "shortcode": code, "employment_type": "Full-time",
            "telecommuting": remote, "department": "Engineering",
            "url": format!("https://apply.workable.com/j/{code}"),
            "application_url": format!("https://apply.workable.com/j/{code}/apply"),
            "published_on": "2026-11-20", "created_at": "2026-11-20",
            "country": country.1, "city": city,
            "locations": [{ "country": country.1, "countryCode": country.0, "city": city, "region": null, "hidden": false }],
            "description": format!("<p>{title}: build the compression platform.</p>")
        })
    };
    vec![
        job(
            "A1B2C3D4E5",
            "Compression Engineer",
            true,
            ("PL", "Poland"),
            "Warsaw",
        ),
        job(
            "F6A7B8C9D0",
            "Office Lead",
            false,
            ("US", "United States"),
            "Austin",
        ),
        job(
            "B1C2D3E4F5",
            "Warehouse Lead",
            false,
            ("DE", "Germany"),
            "Berlin",
        ),
    ]
}

fn workable_hybrid_page(times: usize) -> (&'static str, Value) {
    if times % 2 == 1 {
        (
            "200 OK",
            json!({ "results": [{ "shortcode": "Z9Y8X7W6V5", "workplace": "hybrid" }], "nextPage": "page-2", "total": 2 }),
        )
    } else {
        (
            "200 OK",
            json!({ "results": [{ "shortcode": "F6A7B8C9D0", "workplace": "hybrid" }], "total": 2 }),
        )
    }
}

#[test]
fn lokerid_end_to_end() {
    let stub = stub();
    let home = Home::new("lokerid", &stub);

    let r = home.json(&["ingest", "lokerid", "--pages", "2", "--json"]);
    assert_eq!(r["new"], 2, "{r:#}");
    let asked = stub.log.lock().unwrap().clone();
    assert!(
        asked
            .iter()
            .any(|t| t.starts_with("/cari-lowongan-kerja") && t.contains("_data=routes")),
        "{asked:?}"
    );
    assert!(
        asked
            .iter()
            .any(|t| t.contains(".html") && t.contains("_data=routes")),
        "{asked:?}"
    );
    assert!(
        asked
            .iter()
            .any(|t| t.starts_with("/cari-lowongan-kerja/page/2")),
        "the second page is asked too: {asked:?}"
    );

    let r = home.json(&["search", "--json"]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{r:#}");
    let by_title = |jobs: &[Value], title: &str| {
        jobs.iter()
            .find(|j| j["title"] == title)
            .cloned()
            .unwrap_or_else(|| panic!("{title} missing: {r:#}"))
    };
    let local = by_title(jobs, "Staff Admin Dokumen");
    assert_eq!(local["company"], "PT Contoh");
    assert_eq!(
        local["url"],
        "https://www.loker.id/administrasi/staf-admin/staf-admin-dokumen-pt-contoh-jakarta-selatan.html"
    );
    assert_eq!(local["eligibility"]["workplace"], "onsite", "{local:#}");
    assert_eq!(local["eligibility"]["onsiteCity"], "Jakarta Selatan");
    assert_eq!(local["eligibility"]["countries"], json!(["ID"]));
    assert_eq!(local["pay"]["base"][0]["currency"], "IDR");
    assert_eq!(local["pay"]["base"][0]["period"], "month");
    assert_eq!(
        (
            local["pay"]["base"][0]["min"].clone(),
            local["pay"]["base"][0]["max"].clone()
        ),
        (json!(4000000.0), json!(5000000.0))
    );
    assert_eq!(local["role"]["primary"], "admin", "{local:#}");
    assert!(
        local.get("seniority").is_none() || local["seniority"].is_null(),
        "Staff / Officer is not a staff-engineer level: {local:#}"
    );
    assert_eq!(local["postedAt"], "2026-12-16T02:05:00Z");

    let remote = by_title(jobs, "Host Live Streaming TikTok (WFH)");
    assert_eq!(remote["company"], "PT Contoh Media");
    assert_eq!(
        remote["url"],
        "https://www.loker.id/penjualan/e-commerce/host-live-streaming-pt-contoh-jakarta.html"
    );
    assert_eq!(remote["eligibility"]["workplace"], "remote", "{remote:#}");
    assert_eq!(remote["eligibility"]["countries"], json!(["ID"]));
    assert_eq!(remote["seniority"], "junior", "{remote:#}");
    assert_eq!(
        remote["role"]["primary"], "sales",
        "the parent category Sales / Penjualan reaches the role: {remote:#}"
    );
    assert!(
        remote.get("pay").is_none() || remote["pay"].is_null(),
        "hidden salary stays out: {remote:#}"
    );

    let r = home.json(&["search", "--country", "ID", "--tz", "7", "--json"]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(
        jobs.len(),
        1,
        "on-site job is no without accepting its city: {r:#}"
    );
    assert_eq!(jobs[0]["title"], "Host Live Streaming TikTok (WFH)");
    assert_eq!(jobs[0]["eligible"]["kind"], "yes");

    let r = home.json(&[
        "search",
        "--country",
        "ID",
        "--tz",
        "7",
        "--accept-onsite",
        "Jakarta Selatan",
        "--json",
    ]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{r:#}");
    assert!(jobs.iter().all(|j| j["eligible"]["kind"] == "yes"), "{r:#}");
    let local = by_title(jobs, "Staff Admin Dokumen");
    assert_eq!(local["eligible"]["kind"], "yes");
    assert_eq!(local["eligibility"]["scope"], "onsite");

    let cli = r.clone();
    let mcp = home.mcp_call(
        "search_jobs",
        json!({"country": "ID", "tz": 7, "acceptOnsiteIn": ["Jakarta Selatan"]}),
    );
    assert_eq!(mcp["isError"], false, "{mcp:#}");
    assert_eq!(
        mcp["structuredContent"], cli,
        "acceptOnsiteIn in MCP and CLI agree"
    );

    let r = home.json(&[
        "search",
        "--country",
        "ID",
        "--tz",
        "7",
        "--accept-onsite",
        "Bandung",
        "--json",
    ]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(
        jobs.len(),
        1,
        "a different city keeps the on-site job out: {r:#}"
    );
    assert_eq!(jobs[0]["title"], "Host Live Streaming TikTok (WFH)");

    let bad = home.run(&["search", "--accept-onsite", "Jakarta Selatan", "--json"]);
    assert!(
        !bad.status.success(),
        "accepting a city without a country is an error"
    );

    let ids: Vec<Value> = jobs.iter().map(|j| j["id"].clone()).collect();
    let got = home.mcp_call(
        "get_jobs",
        json!({"ids": ids, "country": "ID", "tz": 7, "acceptOnsiteIn": ["Bandung"]}),
    )["structuredContent"]
        .clone();
    assert_eq!(got["jobs"][0]["eligible"]["kind"], "yes", "{got:#}");
}

#[test]
fn dealls_end_to_end() {
    let stub = stub();
    let home = Home::new("dealls", &stub);

    let r = home.json(&["ingest", "dealls", "--pages", "2", "--json"]);
    assert_eq!(r["new"], 2, "{r:#}");
    let asked = stub.log.lock().unwrap().clone();
    assert!(
        asked.iter().any(|t| t.starts_with("/v1/explore-job/job")
            && t.contains("page=1")
            && t.contains("limit=55")),
        "{asked:?}"
    );
    assert!(
        asked
            .iter()
            .any(|t| t.starts_with("/v1/explore-job/job") && t.contains("page=2")),
        "the second page is asked too: {asked:?}"
    );
    for slug in ["data-entry-86", "graphic-design-intern-2"] {
        let path = format!("/v1/job-portal/job/public/slug/{slug}");
        assert!(asked.contains(&path), "detail {slug}: {asked:?}");
    }

    let r = home.json(&["search", "--json"]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{r:#}");
    let by_title = |title: &str| {
        jobs.iter()
            .find(|j| j["title"] == title)
            .cloned()
            .unwrap_or_else(|| panic!("{title} missing: {r:#}"))
    };
    let local = by_title("Data Entry");
    assert_eq!(local["company"], "PT Contoh");
    assert_eq!(
        local["url"],
        "https://dealls.com/loker/data-entry-86~pt-contoh"
    );
    assert_eq!(local["eligibility"]["workplace"], "onsite", "{local:#}");
    assert_eq!(local["eligibility"]["onsiteCity"], "Jakarta Selatan");
    assert_eq!(local["eligibility"]["countries"], json!(["ID"]));
    assert_eq!(local["eligibility"]["scope"], "onsite");
    assert_eq!(local["employmentType"], "full_time");
    assert_eq!(local["pay"]["base"][0]["currency"], "IDR");
    assert_eq!(local["pay"]["base"][0]["period"], "month");
    assert_eq!(
        (
            local["pay"]["base"][0]["min"].clone(),
            local["pay"]["base"][0]["max"].clone()
        ),
        (json!(5000000.0), json!(6000000.0))
    );
    assert_eq!(local["postedAt"], "2026-12-16T09:00:00Z");

    let remote = by_title("Graphic Design Intern");
    assert_eq!(remote["company"], "PT Contoh Media");
    assert_eq!(remote["url"], "https://careers.example/design-intern");
    assert_eq!(
        remote["sources"][0]["url"],
        "https://dealls.com/loker/graphic-design-intern-2~pt-contoh-media"
    );
    assert_eq!(remote["eligibility"]["workplace"], "remote", "{remote:#}");
    assert_eq!(remote["eligibility"]["elsewhere"], "excluded", "{remote:#}");
    assert_eq!(remote["eligibility"]["countries"], json!(["ID"]));
    assert_eq!(remote["eligibility"]["scope"], "countries");
    assert_eq!(remote["employmentType"], "internship");
    assert_eq!(
        (
            remote["pay"]["base"][0]["min"].clone(),
            remote["pay"]["base"][0]["max"].clone()
        ),
        (json!(1100000.0), json!(1200000.0))
    );

    let r = home.json(&["search", "--country", "ID", "--tz", "7", "--json"]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(
        jobs.len(),
        1,
        "the on-site job is not open to a viewer in Indonesia without accepting its city: {r:#}"
    );
    assert_eq!(jobs[0]["title"], "Graphic Design Intern");
    assert_eq!(jobs[0]["eligible"]["kind"], "yes");

    let r = home.json(&["search", "--country", "US", "--json"]);
    assert_eq!(
        r["jobs"].as_array().unwrap().len(),
        0,
        "domestic ID remote job is excluded outside Indonesia: {r:#}"
    );

    let v = home.json(&["verify", "dealls", "--json"]);
    assert_eq!(v["ok"], true, "{v:#}");
    assert_eq!(v["sources"][0]["source"], "dealls");
    assert_eq!(v["sources"][0]["status"], "pass", "{v:#}");

    let bad_country = home.run(&["ingest", "dealls", "--country", "ID", "--json"]);
    assert!(
        !bad_country.status.success(),
        "dealls does not support --country"
    );
}

#[test]
fn glints_end_to_end() {
    let stub = stub();
    let home = Home::new("glints", &stub);

    let r = home.json(&["ingest", "glints", "--pages", "1", "--json"]);
    assert_eq!(r["new"], 2, "{r:#}");
    let asked = stub.log.lock().unwrap().clone();
    assert!(
        asked.contains(&"/sitemap_index.xml".to_string()),
        "{asked:?}"
    );
    assert!(
        asked.contains(&"/sitemap_job_id_1.xml".to_string()),
        "the first native sitemap is read: {asked:?}"
    );
    assert!(
        !asked
            .iter()
            .any(|t| t.contains("sitemap_job_id_2") || t.contains("sourced_job_id")),
        "pages=1 keeps the first native sitemap only: {asked:?}"
    );
    assert!(
        asked
            .iter()
            .any(|t| t.starts_with("/api/v2-alc/graphql") && t.contains("op=searchJobsV3")),
        "{asked:?}"
    );
    for id in [
        "c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f",
        "e242311c-f3c3-4095-bee8-b172465032a9",
        "bad00000-0000-4000-8000-000000000000",
    ] {
        let path = format!("/api/v2/job/{id}");
        assert!(asked.contains(&path), "detail {id}: {asked:?}");
    }
    let bodies = stub.bodies.lock().unwrap().clone();
    let search = bodies
        .iter()
        .find(|body| body["operationName"] == "searchJobsV3")
        .unwrap_or_else(|| panic!("search request missing: {bodies:?}"));
    let vars = search["variables"]
        .as_object()
        .unwrap_or_else(|| panic!("search variables object missing: {search:#}"));
    assert_eq!(
        vars.len(),
        15,
        "fifteen type-by-arrangement buckets: {vars:?}"
    );
    let first = &vars["b0"];
    assert_eq!(first["CountryCode"], "ID");
    assert_eq!(first["sortBy"], "LATEST");
    assert_eq!(first["pageSize"], 50);
    assert_eq!(first["page"], 1);
    assert_eq!(first["includeExternalJobs"], false);
    assert_eq!(first["type"], json!(["FULL_TIME"]));
    assert_eq!(first["workArrangementOptions"], json!(["ONSITE"]));
    let query = search["query"].as_str().unwrap();
    assert_eq!(query.matches("searchJobsV3(data:").count(), 15, "{query}");
    assert!(
        query.contains("b0: searchJobsV3(data: $b0) { jobsInPage { id updatedAt } }"),
        "{query}"
    );
    assert!(!query.contains("{{"), "{query}");

    let r = home.json(&["search", "--json"]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{r:#}");
    let by_title = |title: &str| {
        jobs.iter()
            .find(|job| job["title"] == title)
            .cloned()
            .unwrap_or_else(|| panic!("{title} missing: {r:#}"))
    };
    let local = by_title("Driver");
    assert_eq!(local["company"], "PT Contoh");
    assert_eq!(
        local["url"],
        "https://glints.com/id/opportunities/jobs/c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f"
    );
    assert_eq!(local["eligibility"]["workplace"], "onsite", "{local:#}");
    assert_eq!(local["eligibility"]["onsiteCity"], "Jakarta Selatan");
    assert_eq!(local["eligibility"]["countries"], json!(["ID"]));
    assert_eq!(local["eligibility"]["scope"], "onsite");
    assert_eq!(local["employmentType"], "full_time");
    assert_eq!(local["pay"]["base"][0]["currency"], "IDR");
    assert_eq!(local["pay"]["base"][0]["period"], "month");
    assert_eq!(
        (
            local["pay"]["base"][0]["min"].clone(),
            local["pay"]["base"][0]["max"].clone()
        ),
        (json!(5000000.0), json!(6000000.0))
    );
    assert_eq!(local["postedAt"], "2026-12-16T09:00:00Z");
    assert_eq!(local["experience"]["minYears"], 1);
    assert_eq!(local["experience"]["maxYears"], 3);

    let remote = by_title("Teknisi");
    assert_eq!(remote["company"], "PT Contoh Media");
    assert_eq!(remote["url"], "https://careers.example/teknisi");
    assert_eq!(
        remote["sources"][0]["url"],
        "https://glints.com/id/opportunities/jobs/e242311c-f3c3-4095-bee8-b172465032a9"
    );
    assert_eq!(remote["eligibility"]["workplace"], "remote", "{remote:#}");
    assert_eq!(remote["eligibility"]["countries"], json!(["ID"]));
    assert_eq!(remote["eligibility"]["scope"], "countries");
    assert_eq!(remote["employmentType"], "contract");
    assert!(remote["pay"].is_null(), "{remote:#}");

    let r = home.json(&["ingest", "glints", "--pages", "1", "--json"]);
    assert_eq!(r["new"], 0, "a second pass refetches no known job: {r:#}");
    assert_eq!(
        r["unchanged"], 2,
        "a second pass refreshes known live jobs so staleness does not close them: {r:#}"
    );
    let asked = stub.log.lock().unwrap().clone();
    for id in [
        "c517b5f1-2ff9-46aa-8b4b-0a1d4b6b788f",
        "e242311c-f3c3-4095-bee8-b172465032a9",
    ] {
        let path = format!("/api/v2/job/{id}");
        assert_eq!(
            asked.iter().filter(|target| *target == &path).count(),
            1,
            "known detail {id} is not fetched twice: {asked:?}"
        );
    }

    let r = home.json(&["search", "--country", "ID", "--tz", "7", "--json"]);
    let jobs = r["jobs"].as_array().unwrap();
    assert_eq!(
        jobs.len(),
        1,
        "the on-site job is not open to a viewer in Indonesia without accepting its city: {r:#}"
    );
    assert_eq!(jobs[0]["title"], "Teknisi");
    assert_eq!(jobs[0]["eligible"]["kind"], "yes");
}

#[test]
fn a_workable_board_is_read_under_its_lower_case_account() {
    let stub = stub();
    let home = Home::new("workable-board", &stub);
    let r = home.ingest("workable:PiedPiper");
    assert_eq!(r["new"], 3, "{r:#}");
    let workplace = |q: &str| {
        let found = home.json(&["search", q, "--json"]);
        found["jobs"][0]["eligibility"]["workplace"].clone()
    };
    assert_eq!(
        (workplace("office"), workplace("warehouse")),
        (json!("hybrid"), json!("onsite")),
        "the widget says only telecommuting or not; Workable's hybrid list tells hybrid from on-site"
    );
    let jobs = home.json(&["search", "compression", "--json"]);
    let job = &jobs["jobs"][0];
    assert_eq!(job["company"], "Pied Piper", "{job:#}");
    assert_eq!(job["eligibility"]["countries"], json!(["PL"]), "{job:#}");
    assert_eq!(
        job["url"], "https://apply.workable.com/j/A1B2C3D4E5/apply",
        "{job:#}"
    );
    assert_eq!(
        *stub.log.lock().unwrap(),
        [
            "/api/v1/widget/accounts/piedpiper?details=true",
            "/api/v3/accounts/piedpiper/jobs",
            "/api/v3/accounts/piedpiper/jobs"
        ]
    );
    assert_eq!(
        *stub.bodies.lock().unwrap(),
        [
            json!({ "workplace": ["hybrid"] }),
            json!({ "workplace": ["hybrid"], "token": "page-2" })
        ],
        "the hybrid list is asked page by page"
    );

    let gone = home.run(&["ingest", "workable:nobody", "--json"]);
    assert!(
        !gone.status.success(),
        "an account Workable doesn't know is an error"
    );
}

#[test]
fn a_workable_board_that_disappears_is_fetched_no_more() {
    let stub = stub();
    let home = Home::new("workable-fading", &stub);
    std::fs::create_dir_all(&home.dir).unwrap();
    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n\n[[sources]]\nid = \"greenhouse:acme\"\n\n[discovery]\ningest = true\n",
    )
    .unwrap();
    let list = home.dir.join("boards.txt");
    std::fs::write(&list, "workable:fading\n").unwrap();
    let found = home.json(&["discover", "--from", list.to_str().unwrap(), "--json"]);
    assert_eq!(found["checked"]["live"], 1, "{found:#}");

    let first = home.run(&["ingest", "--all", "--json"]);
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["ok"], false, "the account is gone: {first:#}");
    let second = home.json(&["ingest", "--all", "--json"]);
    assert_eq!(
        (
            second["ok"].clone(),
            second["sources"].as_array().map(Vec::len)
        ),
        (json!(true), Some(1)),
        "a 404 from ingest marks the board missing: {second:#}"
    );
}

#[test]
fn a_peer_reset_mid_write_does_not_kill_ingest_with_sigpipe() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let done = stop.clone();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let big_token = format!("BIGTOKEN{}", "A".repeat(8 * 1024 * 1024));
        let hybrid_page =
            format!("{{\"results\":[{{\"shortcode\":\"A1\"}}],\"nextPage\":\"{big_token}\"}}");
        let widget = "{\"name\":\"Test\",\"jobs\":[{\"shortcode\":\"A1\",\"title\":\"Dev\",\"url\":\"https://apply.workable.com/j/A1\",\"telecommuting\":false}]}";
        let gh = json!({ "jobs": greenhouse() }).to_string();
        while !done.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let hybrid_page = hybrid_page.clone();
            let gh = gh.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 65536];
                let Ok(n) = stream.read(&mut buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                if head.contains("/v1/boards/acme/jobs") {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{gh}",
                        gh.len()
                    );
                } else if head.contains("/api/v1/widget/accounts/") {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{widget}",
                        widget.len()
                    );
                } else if head.starts_with("POST ") && !head.contains("BIGTOKEN") {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{hybrid_page}",
                        hybrid_page.len()
                    );
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    drop(stream);
                }
            });
        }
    });

    let dir = std::env::temp_dir().join(format!("loker-e2e-sigpipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "version = 1\n\n[[sources]]\nid = \"greenhouse:acme\"\n\n[[sources]]\nid = \"workable:b0\"\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_loker"))
        .args(["ingest", "--all", "--json"])
        .env("LOKER_HOME", &dir)
        .env("LOKER_FETCH_BASE", &base)
        .env("RUST_LOG", "error")
        .output()
        .unwrap();
    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        out.status.code(),
        Some(1),
        "must exit cleanly with code 1 instead of dying to SIGPIPE: status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ok"], false, "{report:#}");
    let sources = report["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2, "{report:#}");
    assert!(
        sources
            .iter()
            .any(|s| s["source"] == "greenhouse:acme" && s["error"].is_null()),
        "{report:#}"
    );
    assert!(
        sources
            .iter()
            .any(|s| s["source"] == "workable:b0" && s["error"].is_string()),
        "{report:#}"
    );
}

#[cfg(unix)]
#[test]
fn closed_stdout_pipe_exits_quietly_for_printing_commands() {
    let stub = stub();
    let home = Home::new("closed-pipe", &stub);
    std::fs::create_dir_all(&home.dir).unwrap();
    std::fs::write(
        home.dir.join("config.toml"),
        "version = 1\n\n[[sources]]\nid = \"greenhouse:acme\"\n\n[[sources]]\nid = \"ashby:globex\"\n",
    )
    .unwrap();
    let _ = home.json(&["ingest", "--all", "--json"]);

    let run_closed_pipe = |args: &[&str], read_one: bool| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_loker"))
            .args(args)
            .env("LOKER_HOME", &home.dir)
            .env("LOKER_FETCH_BASE", &stub.base)
            .env("RUST_LOG", "error")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        if read_one {
            let mut one = [0u8; 1];
            let _ = stdout.read(&mut one);
        }
        drop(stdout);
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "args={args:?} read_one={read_one} status={:?} stderr={stderr}",
            out.status
        );
        assert!(
            !stderr.contains("panicked") && !stderr.contains("Broken pipe"),
            "args={args:?} read_one={read_one} stderr={stderr}"
        );
    };

    for args in [
        &["--help"][..],
        &["schema"][..],
        &["skill", "show"][..],
        &["roles"][..],
        &["roles", "--json"][..],
        &["search"][..],
        &["search", "--json"][..],
        &["stats"][..],
        &["sources", "eval"][..],
        &["config", "check"][..],
        &["ingest", "--all"][..],
    ] {
        run_closed_pipe(args, true);
        run_closed_pipe(args, false);
    }
}

#[test]
fn ingest_all_reports_every_board_once_when_some_fail_slow_or_close() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let done = stop.clone();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let gh = json!({ "jobs": greenhouse() }).to_string();
        let ash = json!({ "apiVersion": "1", "jobs": ashby() }).to_string();
        while !done.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let gh = gh.clone();
            let ash = ash.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let Ok(n) = stream.read(&mut buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let target = head.split_whitespace().nth(1).unwrap_or("/");
                if target.starts_with("/v1/boards/ok1/") || target.starts_with("/v1/boards/ok2/") {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{gh}",
                        gh.len()
                    );
                } else if target.starts_with("/posting-api/job-board/slowok") {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ash}",
                        ash.len()
                    );
                } else if target.starts_with("/v1/boards/err500/") {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                } else if target.starts_with("/v1/boards/badjson/") {
                    let bad = "not-json";
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad}",
                        bad.len()
                    );
                } else if target.starts_with("/posting-api/job-board/dropconn") {
                    drop(stream);
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            });
        }
    });

    let dir = std::env::temp_dir().join(format!("loker-e2e-mixed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "version = 1\n\
         [[sources]]\nid = \"greenhouse:ok1\"\n\
         [[sources]]\nid = \"greenhouse:err500\"\n\
         [[sources]]\nid = \"greenhouse:badjson\"\n\
         [[sources]]\nid = \"greenhouse:missing\"\n\
         [[sources]]\nid = \"ashby:slowok\"\n\
         [[sources]]\nid = \"ashby:dropconn\"\n\
         [[sources]]\nid = \"greenhouse:ok2\"\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_loker"))
        .args(["ingest", "--all", "--json"])
        .env("LOKER_HOME", &dir)
        .env("LOKER_FETCH_BASE", &base)
        .env("RUST_LOG", "error")
        .output()
        .unwrap();
    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(out.status.code(), Some(1), "status={:?}", out.status);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ok"], false, "{report:#}");
    let sources = report["sources"].as_array().unwrap();
    let names: Vec<&str> = sources
        .iter()
        .map(|s| s["source"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "greenhouse:ok1",
            "greenhouse:err500",
            "greenhouse:badjson",
            "greenhouse:missing",
            "ashby:slowok",
            "ashby:dropconn",
            "greenhouse:ok2",
        ],
        "{report:#}"
    );
    for ok in ["greenhouse:ok1", "greenhouse:ok2", "ashby:slowok"] {
        let entry = sources.iter().find(|s| s["source"] == ok).unwrap();
        assert!(
            entry["error"].is_null() && entry["stats"].is_object(),
            "{entry:#}"
        );
    }
    for fail in [
        "greenhouse:err500",
        "greenhouse:badjson",
        "greenhouse:missing",
        "ashby:dropconn",
    ] {
        let entry = sources.iter().find(|s| s["source"] == fail).unwrap();
        assert!(
            entry["error"].is_string() && entry["stats"].is_null(),
            "{entry:#}"
        );
    }
}

fn jsonld_index(shrink: bool) -> String {
    if shrink {
        r#"<html><body>
          <a href="/careers/systems-engineer">Systems Engineer</a>
        </body></html>"#
            .into()
    } else {
        r#"<html><body>
          <a href="/careers">Careers</a>
          <a href="/careers/systems-engineer">Systems Engineer</a>
          <a href="/careers/research-scientist">Research Scientist</a>
          <a href="https://other.example/careers/ignored">Ignored</a>
        </body></html>"#
            .into()
    }
}

fn jsonld_detail(index: usize) -> String {
    let posting = if index == 0 {
        json!({
            "@context": "https://schema.org",
            "@type": "JobPosting",
            "title": "Systems Engineer",
            "description": "<p>Remote · Americas (US time zones)</p><p>Build distributed Rust infrastructure.</p>",
            "datePosted": "2026-12-01",
            "employmentType": "FULL_TIME",
            "hiringOrganization": {
                "@type": "Organization",
                "name": "JsonLd Labs",
                "url": "https://jsonld.example/"
            },
            "url": "https://jsonld.example/careers/systems-engineer",
            "jobLocationType": "TELECOMMUTE"
        })
    } else {
        json!({
            "@context": "https://schema.org",
            "@type": "JobPosting",
            "title": "Research Scientist",
            "description": "<p>Work on open models in Berlin.</p>",
            "datePosted": "2026-12-02",
            "employmentType": "FULL_TIME",
            "hiringOrganization": {
                "@type": "Organization",
                "name": "JsonLd Labs"
            },
            "url": "https://jsonld.example/careers/research-scientist",
            "jobLocation": {
                "@type": "Place",
                "address": {
                    "@type": "PostalAddress",
                    "addressLocality": "Berlin",
                    "addressCountry": "DE"
                }
            }
        })
    };
    format!(
        "<html><head><script type=\"application/ld+json\">{posting}</script></head><body></body></html>"
    )
}

#[test]
fn jsonld_careers_page_reads_and_closes_removed_roles() {
    let stub = stub();
    let home = Home::new("jsonld", &stub);

    let first = home.json(&["ingest", "jsonld:https://jsonld.example/careers", "--json"]);
    assert_eq!(first["fetched"], 2, "{first:#}");
    assert_eq!(first["new"], 2, "{first:#}");

    let us = home.json(&["search", "Systems", "--country", "US", "--json"]);
    assert_eq!(us["total"], 1, "{us:#}");
    assert_eq!(us["jobs"][0]["company"], "JsonLd Labs");
    assert_eq!(
        us["jobs"][0]["sources"][0]["source"],
        "jsonld:jsonld.example/careers"
    );
    assert_eq!(us["jobs"][0]["eligible"]["kind"], "yes");

    let de = home.json(&[
        "search",
        "Research",
        "--country",
        "DE",
        "--accept-onsite",
        "Berlin",
        "--json",
    ]);
    assert_eq!(de["total"], 1, "{de:#}");
    assert_eq!(de["jobs"][0]["eligible"]["kind"], "yes");

    stub.shrink.store(true, Ordering::Relaxed);
    let second = home.json(&["ingest", "jsonld:jsonld.example/careers", "--json"]);
    assert_eq!(second["fetched"], 1, "{second:#}");
    assert_eq!(second["closed"], 1, "{second:#}");

    let after = home.json(&[
        "search",
        "Research",
        "--country",
        "DE",
        "--accept-onsite",
        "Berlin",
        "--json",
    ]);
    assert_eq!(after["total"], 0, "{after:#}");

    let verified = home.json(&["verify", "jsonld:jsonld.example/careers", "--json"]);
    assert_eq!(verified["ok"], true, "{verified:#}");
}
