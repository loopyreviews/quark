//! The gateway's request series on `/metrics`: rendered once, by the gateway, with the labels the
//! built-in dashboards select on.

use super::*;

const SCRAPE_TOKEN: &str = "scrape-me";
const DEMO: &str = "demo-ada.gw.example.com";
const BROKEN: &str = "broken-ada.gw.example.com";

/// A server with monitoring on. Prometheus itself is not needed: nothing here queries it.
async fn monitored() -> Edge {
    Edge::start_with(|c| {
        c.metrics.prometheus_url = Some(url::Url::parse("http://127.0.0.1:9/").unwrap());
        c.metrics.token = Some(quark_server::config::Secret::new(SCRAPE_TOKEN));
    })
    .await
}

/// A label matcher of a PromQL selector: `name`, `=` or `!=`, `value`.
struct Matcher {
    name: String,
    equal: bool,
    value: String,
}

/// Every selector naming a `quark_gateway_` family in `query`, as the family and its matchers.
/// Regular-expression matchers are refused, so a new query states what it needs plainly or this
/// test is taught to read it.
fn gateway_selectors(query: &str) -> Vec<(String, Vec<Matcher>)> {
    let mut out = Vec::new();
    let mut rest = query;
    while let Some(at) = rest.find("quark_gateway_") {
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(tail.len());
        let family = tail[..end].to_string();
        let mut matchers = Vec::new();
        if let Some(body) = tail[end..].strip_prefix('{') {
            let close = body.find('}').expect("a closed selector");
            for part in body[..close].split(',').filter(|p| !p.trim().is_empty()) {
                assert!(
                    !part.contains("=~") && !part.contains("!~"),
                    "{query}: teach this test regular-expression matchers before using them"
                );
                let (name, equal, value) = match part.split_once("!=") {
                    Some((n, v)) => (n, false, v),
                    None => {
                        let (n, v) = part.split_once('=').expect("a label matcher");
                        (n, true, v)
                    }
                };
                matchers.push(Matcher {
                    name: name.trim().to_string(),
                    equal,
                    value: value.trim().trim_matches('"').to_string(),
                });
            }
        }
        out.push((family, matchers));
        rest = &tail[end..];
    }
    out
}

/// The labels of one sample line, `name{a="x",b="y"} 1`.
fn sample_labels(line: &str) -> Option<(&str, HashMap<String, String>)> {
    let (name, rest) = line.split_once('{')?;
    let (body, _) = rest.rsplit_once('}')?;
    let mut labels = HashMap::new();
    for part in body.split("\",") {
        let (k, v) = part.split_once("=\"")?;
        labels.insert(k.to_string(), v.trim_end_matches('"').to_string());
    }
    Some((name, labels))
}

fn selects(text: &str, family: &str, matchers: &[Matcher]) -> bool {
    text.lines()
        .filter_map(sample_labels)
        .filter(|(name, _)| *name == family)
        .any(|(_, labels)| {
            matchers
                .iter()
                // Prometheus adds `job` when it scrapes; the text never carries it.
                .filter(|m| m.name != "job")
                .all(|m| {
                    let v = labels.get(&m.name).map(String::as_str).unwrap_or("");
                    (v == m.value) == m.equal
                })
        })
}

async fn scrape(e: &Edge) -> String {
    let r = e
        .api(Method::GET, "/metrics")
        .bearer(SCRAPE_TOKEN)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.text()
}

#[tokio::test]
async fn every_gateway_query_of_the_built_in_dashboards_selects_a_rendered_series() {
    let e = monitored().await;
    let ada = e.setup().await;
    let demo = e
        .running_service(&ada, "ada", web("demo"), upstream().await)
        .await;
    let broken = e
        .running_service(&ada, "ada", web("broken"), impostor(503, "down").await)
        .await;
    let demo_id = demo["id"].as_str().unwrap();
    let token = e.token(&ada, "laptop").await;
    for (host, status) in [(DEMO, 200), (BROKEN, 503)] {
        let r = e
            .private(Method::GET, host, "/")
            .bearer(&token)
            .send()
            .await;
        assert_eq!(r.status, status, "{host}: {}", r.text());
    }
    let text = scrape(&e).await;

    // One source: each family is declared once.
    for family in [
        "quark_gateway_requests_total",
        "quark_gateway_request_duration_seconds",
    ] {
        assert_eq!(
            text.matches(&format!("# TYPE {family} ")).count(),
            1,
            "{family} is declared once:\n{text}"
        );
    }
    let broken_id = broken["id"].as_str().unwrap();
    assert!(
        text.contains(&format!("quark_id=\"{broken_id}\""))
            && text.contains("status_class=\"5xx\""),
        "{text}"
    );

    let target = |service: &str| quark_model::DashboardTarget {
        job: Some("j-0000000000".into()),
        service: Some(service.into()),
        pipeline: Some("site".into()),
    };
    let dashboards = [
        quark_observe::job_dashboard("j-0000000000"),
        quark_observe::service_dashboard(demo_id),
        quark_observe::personal_dashboard("ada"),
        quark_observe::pipeline_dashboard("ada", "site"),
        quark_observe::platform_dashboard(),
    ];
    let mut checked = 0;
    for dashboard in &dashboards {
        for chart in &dashboard.charts {
            // The server errors chart selects the broken service; the rest the healthy one.
            let service = if chart.query.contains("5xx") {
                broken_id
            } else {
                demo_id
            };
            let query = quark_observe::substitute(&target(service), &chart.query).unwrap();
            for (family, matchers) in gateway_selectors(&query) {
                assert!(
                    selects(&text, &family, &matchers),
                    "\"{}\" in {} selects nothing the gateway renders: {query}\n{text}",
                    chart.title,
                    dashboard.name
                );
                checked += 1;
            }
        }
    }
    assert!(checked >= 3, "the service dashboard charts the gateway");
}

#[tokio::test]
async fn without_monitoring_the_gateway_still_serves() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    e.running_service(&ada, "ada", web("demo"), upstream().await)
        .await;
    let token = e.token(&ada, "laptop").await;
    let r = e
        .private(Method::GET, DEMO, "/")
        .bearer(&token)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
}
