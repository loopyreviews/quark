//! Port mode: with QUARK_GATEWAY_PORTS and no wildcard DNS, services and controls are reached on
//! the dashboard's host through a port each, sign-in works across ports, cookies stay apart, and
//! ports are kept, freed and run out.

use super::*;
use quark_server::config::PortRange;

/// `n` consecutive ports free on 127.0.0.1, and no other test's.
///
/// The server takes them a moment after this look, and meanwhile every other test here listens
/// on ports the system picks: from 32768 up on Linux, from 49152 up on macOS. A range from among
/// those was now and then taken in between, and the test failed with "address already in use".
/// These come from below both, dealt in turn so that no two tests are given the same one.
fn free_ports(n: u16) -> PortRange {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU16, Ordering};
    const FIRST: u16 = 20000;
    const SPAN: u16 = 10000;
    static NEXT: OnceLock<AtomicU16> = OnceLock::new();
    // A new place to start each run, so a port a run before left busy is not met again at once.
    let next = NEXT.get_or_init(|| AtomicU16::new(rand::random::<u16>() % SPAN));
    for _ in 0..200 {
        let offset = next.fetch_add(n, Ordering::Relaxed) % SPAN;
        if offset > SPAN - n {
            // It would run past the end of the span: take the next.
            continue;
        }
        let first = FIRST + offset;
        let last = first + n - 1;
        if (first..=last).all(|p| std::net::TcpListener::bind(("127.0.0.1", p)).is_ok()) {
            return PortRange { first, last };
        }
    }
    panic!("no {n} consecutive free ports");
}

/// Port mode only: no private address pattern.
async fn ports_only(n: u16) -> (Edge, PortRange) {
    let range = free_ports(n);
    let e = Edge::start_with(|c| {
        c.gateway.private_url = None;
        c.gateway.ports = Some(range);
    })
    .await;
    (e, range)
}

fn with_access(name: &str, access: Value) -> Value {
    let mut s = web(name);
    s["expose"] = json!({"access": access});
    s
}

fn urls(v: &Value) -> Vec<String> {
    v["urls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["url"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn services_and_controls_are_reached_through_their_ports() {
    let (e, r) = ports_only(3).await;
    let ada = e.setup().await;
    let up = upstream().await;
    let svc = e
        .running_service(
            &ada,
            "ada",
            with_access("demo", json!({"mode": "open"})),
            up,
        )
        .await;
    assert_eq!(urls(&svc), [format!("http://{BASE_HOST}:{}", r.first)]);
    assert!(svc.get("message").is_none(), "{svc}");

    // The port names the service, whatever the Host says, and Quark's cookies, which the
    // browser sends to every port of the host, never reach it.
    for host in [
        format!("{BASE_HOST}:{}", r.first),
        "elsewhere.example.com".into(),
    ] {
        let resp = e
            .on_port(Method::GET, r.first, "/hello")
            .header("host", &host)
            .header(
                "cookie",
                &format!(
                    "quark_session={}; quark_csrf={}; theme=dark",
                    ada.cookie, ada.csrf
                ),
            )
            .send()
            .await;
        assert_eq!(resp.status, 200, "{host}: {}", resp.text());
        assert_eq!(resp.json()["path"], "/hello");
        assert_eq!(resp.json()["headers"]["cookie"], "theme=dark");
    }

    // A control gets the next port, and its page is served there.
    let r2 = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({
            "name": "panel", "title": "Demo panel", "services": ["demo"],
            "expose": {"access": {"mode": "quark"}},
        }))
        .send()
        .await;
    assert_eq!(r2.status, 201, "{}", r2.text());
    assert_eq!(
        urls(&r2.json()),
        [format!("http://{BASE_HOST}:{}", r.first + 1)]
    );
    e.refresh().await;
    let token = e.token(&ada, "laptop").await;
    let page = e
        .on_port(Method::GET, r.first + 1, "/")
        .bearer(&token)
        .send()
        .await;
    assert_eq!(page.status, 200, "{}", page.text());
    assert!(page.text().contains("Demo panel"), "{}", page.text());

    // A port nobody holds knows no route.
    let none = e.on_port(Method::GET, r.last, "/").send().await;
    assert_eq!(none.status, 404, "{}", none.text());
}

#[tokio::test]
async fn sign_in_comes_back_through_the_port_and_opens_only_that_one() {
    let (e, r) = ports_only(2).await;
    let ada = e.setup().await;
    let up = upstream().await;
    for name in ["demo", "other"] {
        e.running_service(&ada, "ada", with_access(name, json!({"mode": "quark"})), up)
            .await;
    }
    let (demo, other) = (r.first, r.first + 1);

    let resp = e
        .on_port(Method::GET, demo, "/page?q=1")
        .html()
        .send()
        .await;
    assert_eq!(resp.status, 302, "{}", resp.text());
    let to = url::Url::parse(&resp.location()).unwrap();
    assert_eq!(to.host_str(), Some(BASE_HOST));
    assert_eq!(to.path(), "/gateway/authorize");

    // The dashboard, signed in, sends the browser back to the same port with a grant.
    let resp = e
        .api(
            Method::GET,
            &format!("{}?{}", to.path(), to.query().unwrap()),
        )
        .session(&ada)
        .send()
        .await;
    assert_eq!(resp.status, 302, "{}", resp.text());
    let back = url::Url::parse(&resp.location()).unwrap();
    assert_eq!(
        (back.scheme(), back.host_str(), back.port()),
        ("http", Some(BASE_HOST), Some(demo))
    );
    let callback = format!("{}?{}", back.path(), back.query().unwrap());

    // The grant is the route's: on another port it is refused.
    let resp = e.on_port(Method::GET, other, &callback).send().await;
    assert_eq!(resp.status, 400, "{}", resp.text());

    let resp = e.on_port(Method::GET, demo, &callback).send().await;
    assert_eq!(resp.status, 303, "{}", resp.text());
    assert_eq!(resp.location(), "/page?q=1");
    let jar = resp.jar();
    assert!(jar.starts_with(&format!("quark_gateway_{demo}=")), "{jar}");

    let resp = e
        .on_port(Method::GET, demo, "/page")
        .header("cookie", &jar)
        .send()
        .await;
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(resp.json()["headers"]["x-quark-user"], "ada");

    // The browser sends the cookie to the other port too; there it is no sign-in.
    let resp = e
        .on_port(Method::GET, other, "/page")
        .header("cookie", &jar)
        .html()
        .send()
        .await;
    assert_eq!(resp.status, 302, "{}", resp.text());
}

#[tokio::test]
async fn ports_are_kept_freed_and_run_out() {
    let (e, r) = ports_only(2).await;
    let ada = e.setup().await;
    let up = upstream().await;
    let a = e.running_service(&ada, "ada", web("a"), up).await;
    let b = e.running_service(&ada, "ada", web("b"), up).await;
    assert_eq!(urls(&b), [format!("http://{BASE_HOST}:{}", r.last)]);

    // No port left: the service is still made, and says why it has no address.
    let c = e
        .api(Method::POST, "/api/v1/services")
        .session(&ada)
        .json(web("c"))
        .send()
        .await;
    assert_eq!(c.status, 201, "{}", c.text());
    let c = c.json();
    assert!(urls(&c).is_empty(), "{c}");
    let message = c["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("QUARK_GATEWAY_PORTS") && message.contains(&r.to_string()),
        "{c}"
    );

    // Deleting a frees its port for c; b keeps its own.
    let id = a["id"].as_str().unwrap();
    let del = e
        .api(Method::DELETE, &format!("/api/v1/services/{id}"))
        .session(&ada)
        .send()
        .await;
    assert!(del.status < 300, "{}", del.text());
    e.settle().await;
    e.refresh().await;
    let id = c["id"].as_str().unwrap();
    let c = e
        .api(Method::GET, &format!("/api/v1/services/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(urls(&c), [format!("http://{BASE_HOST}:{}", r.first)]);
    assert!(
        !c["message"]
            .as_str()
            .unwrap_or_default()
            .contains("QUARK_GATEWAY_PORTS"),
        "{c}"
    );
    let id = b["id"].as_str().unwrap();
    let b = e
        .api(Method::GET, &format!("/api/v1/services/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(urls(&b), [format!("http://{BASE_HOST}:{}", r.last)]);
}

#[tokio::test]
async fn with_a_private_pattern_too_a_route_has_both_addresses() {
    let range = free_ports(1);
    let e = Edge::start_with(|c| c.gateway.ports = Some(range)).await;
    let ada = e.setup().await;
    let svc = e
        .running_service(&ada, "ada", web("demo"), upstream().await)
        .await;
    assert_eq!(
        urls(&svc),
        [
            "http://demo-ada.gw.example.com:8081".to_string(),
            format!("http://{BASE_HOST}:{}", range.first),
        ]
    );
}

#[tokio::test]
async fn a_taken_port_of_the_range_stops_start_up_naming_the_variable() {
    let range = free_ports(3);
    let held = std::net::TcpListener::bind(("127.0.0.1", range.first + 1)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::for_tests(dir.path(), SETUP_TOKEN);
    config.gateway_listen = "127.0.0.1:0".parse().unwrap();
    config.public_gateway_listen = "127.0.0.1:0".parse().unwrap();
    config.gateway.ports = Some(range);
    let (state, _) = AppState::new(Parts {
        store: Store::open(dir.path()).await.unwrap(),
        config,
        cluster: Arc::new(FakeCluster::scripted()),
        clock: Arc::new(ManualClock::new(chrono::Utc::now())),
    })
    .await
    .unwrap();
    let err = state
        .modules
        .iter()
        .find_map(|m| m.prepare(&state).err())
        .expect("a taken port is an error");
    let text = err.to_string();
    assert!(text.starts_with("QUARK_GATEWAY_PORTS:"), "{text}");
    assert!(text.contains(&(range.first + 1).to_string()), "{text}");
    drop(held);
}
