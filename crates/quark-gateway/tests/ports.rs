//! Routing by port: a request on a port of the range is for the route holding the port, each
//! route's sign-in cookie has its own name, and single sign-on comes back to the port.

mod common;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use common::*;
use http::StatusCode;
use quark_gateway::*;
use quark_model::service::Access;
use tokio::net::TcpListener;

const HOST: &str = "quark.example.com";

#[derive(Default)]
struct Ports(Mutex<HashMap<u16, String>>);

impl PortRoutes for Ports {
    fn host(&self) -> &str {
        HOST
    }
    fn hostname(&self, port: u16) -> Option<String> {
        self.0.lock().unwrap().get(&port).cloned()
    }
    fn port(&self, hostname: &str) -> Option<u16> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|(_, h)| h.as_str() == hostname)
            .map(|(p, _)| *p)
    }
}

/// A gateway with the routes `demo-ada` and `other-ada`, each holding a port, and a third port
/// nobody holds.
struct PortHarness {
    h: Harness,
    demo: SocketAddr,
    other: SocketAddr,
    free: SocketAddr,
}

async fn port_listener() -> (SocketAddr, TcpListener) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    (l.local_addr().unwrap(), l)
}

async fn with_ports(access: Access) -> PortHarness {
    let ports = Arc::new(Ports::default());
    let p = ports.clone();
    let h = harness_with(move |c| c.port_routes = Some(p)).await;
    let mut addrs = Vec::new();
    for _ in 0..3 {
        let (addr, l) = port_listener().await;
        let gw = h.gw.clone();
        tokio::spawn(async move {
            gw.serve(l, Listener::port(addr.port()), std::future::pending())
                .await
        });
        addrs.push(addr);
    }
    for (name, addr) in [("demo", addrs[0]), ("other", addrs[1])] {
        let hostname = format!("{name}-ada.ports.example.com");
        ports
            .0
            .lock()
            .unwrap()
            .insert(addr.port(), hostname.clone());
        h.routes.insert(
            &hostname,
            service_route(
                &format!("s-{name}"),
                name,
                "ada",
                h.upstream.addr,
                access.clone(),
            ),
        );
    }
    PortHarness {
        h,
        demo: addrs[0],
        other: addrs[1],
        free: addrs[2],
    }
}

fn on(addr: SocketAddr) -> String {
    format!("{HOST}:{}", addr.port())
}

#[tokio::test]
async fn the_port_names_the_route_whatever_the_host() {
    let p = with_ports(Access::Open).await;
    for host in [on(p.demo), "anything.example.com".into()] {
        let resp = send(p.demo, get(&host, "/x").body(body("")).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK, "{host}");
        assert_eq!(json(resp).await["uri"], "/x");
    }
    let resp = send(p.free, html(get(&on(p.free), "/")).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND, "a port nobody holds");
}

#[tokio::test]
async fn sign_in_comes_back_to_the_port_and_opens_only_its_route() {
    let p = with_ports(Access::Quark { users: vec![] }).await;
    let resp = send(
        p.demo,
        html(get(&on(p.demo), "/lab?tab=2")).body(body("")).unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let to = location(&resp);
    assert!(
        to.starts_with(&format!("{BASE_URL}{AUTHORIZE_PATH}?return=")),
        "{to}"
    );
    let query = to.split_once('?').unwrap().1.to_string();

    let resp = p.h.gw.authorize(Some(&query), Some("ada")).await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let callback = resp.headers()["location"].to_str().unwrap().to_string();
    let back = format!("http://{}", on(p.demo));
    assert!(
        callback.starts_with(&format!("{back}/_quark/callback?grant=")),
        "{callback}"
    );
    let path = callback.strip_prefix(&back).unwrap().to_string();

    // A grant for one port is refused on another.
    let resp = send(p.other, get(&on(p.other), &path).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = send(p.demo, get(&on(p.demo), &path).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&resp), "/lab?tab=2");
    let jar = cookie(resp.headers());
    assert!(
        jar.starts_with(&format!("quark_gateway_{}=", p.demo.port())),
        "a cookie named for the route: {jar}"
    );

    let resp = send(
        p.demo,
        get(&on(p.demo), "/lab")
            .header("cookie", &jar)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let echo = json(resp).await;
    assert_eq!(echoed_header(&echo, "x-quark-user").as_deref(), Some("ada"));
    assert_eq!(
        echoed_header(&echo, "cookie"),
        None,
        "the grant stays with the gateway"
    );

    // The browser sends that cookie to every port of the host. On another route it is no
    // sign-in, even renamed to that route's name.
    let renamed = jar.replace(
        &format!("quark_gateway_{}", p.demo.port()),
        &format!("quark_gateway_{}", p.other.port()),
    );
    for jar in [jar.clone(), renamed] {
        let resp = send(
            p.other,
            html(get(&on(p.other), "/"))
                .header("cookie", &jar)
                .body(body(""))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::FOUND, "{jar}");
    }
}

#[tokio::test]
async fn a_return_to_a_port_nobody_holds_is_refused() {
    let p = with_ports(Access::Quark { users: vec![] }).await;
    let query = format!("return={}", urlencoding(&format!("http://{}/", on(p.free))));
    let resp = p.h.gw.authorize(Some(&query), Some("ada")).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    // Over https, a port of the range is not where the route is.
    let query = format!(
        "return={}",
        urlencoding(&format!("https://{}/", on(p.demo)))
    );
    let resp = p.h.gw.authorize(Some(&query), Some("ada")).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn quark_cookies_sent_to_every_port_never_reach_a_service() {
    let p = with_ports(Access::Open).await;
    let resp = send(
        p.demo,
        get(&on(p.demo), "/")
            .header(
                "cookie",
                format!(
                    "quark_session=s; quark_csrf=c; quark_gateway_{}=g; theme=dark",
                    p.other.port()
                ),
            )
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let echo = json(resp).await;
    assert_eq!(
        echoed_header(&echo, "cookie").as_deref(),
        Some("theme=dark")
    );
}

#[tokio::test]
async fn a_password_route_on_a_port_never_makes_a_browser_remember_basic() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    let p = with_ports(Access::Password {
        secret: "demo-password".into(),
    })
    .await;
    p.h.secrets.set("ada", "demo-password", "correct horse");
    // A port passes to another route when its own goes, and a browser sends what it answered a
    // Basic challenge with to the same host and port again, unasked. So no challenge here.
    let resp = send(p.demo, get(&on(p.demo), "/").body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(resp.headers().get("www-authenticate").is_none());
    let bad = format!("Basic {}", STANDARD.encode("whoever:nope"));
    let resp = send(
        p.demo,
        get(&on(p.demo), "/")
            .header("authorization", &bad)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(resp.headers().get("www-authenticate").is_none());

    // A script that sends the password unasked still gets in, and a browser gets the form.
    let good = format!("Basic {}", STANDARD.encode("whoever:correct horse"));
    let resp = send(
        p.demo,
        get(&on(p.demo), "/")
            .header("authorization", &good)
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        echoed_header(&json(resp).await, "authorization").is_none(),
        "the password is not handed on"
    );
    let resp = send(p.demo, html(get(&on(p.demo), "/")).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    assert!(location(&resp).starts_with("/_quark/login"));
}

fn urlencoding(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}
