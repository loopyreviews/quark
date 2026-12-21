//! The edge: whose forwarding headers are believed, plain HTTP from the edge, the reachability
//! probe, Quark's own cookies, and Quark's own address handed to Quark.

mod common;

use std::net::IpAddr;
use std::sync::Arc;

use async_trait::async_trait;
use common::*;
use http::{Request, Response, StatusCode};
use quark_gateway::*;
use quark_model::service::Access;

const HOST: &str = "demo-ada.example.com";

struct Only(IpAddr);

impl TrustedPeers for Only {
    fn trusted(&self, peer: IpAddr, _host: &str) -> bool {
        peer == self.0
    }
}

fn open_published(h: &Harness) {
    let mut r = service_route("s-demo", "demo", "ada", h.upstream.addr, Access::Open);
    r.published = true;
    h.routes.insert(HOST, r);
}

#[tokio::test]
async fn forwarding_headers_count_only_from_trusted_peers() {
    // The test connects from 127.0.0.1: first trusted, then not.
    for (trusted_ip, believed) in [("127.0.0.1", true), ("10.9.9.9", false)] {
        let ip: IpAddr = trusted_ip.parse().unwrap();
        let h = harness_with(|c| c.trusted_peers = Some(Arc::new(Only(ip)))).await;
        open_published(&h);
        let resp = send(
            h.public,
            get(HOST, "/")
                .header("cf-connecting-ip", "198.51.100.7")
                .header("x-forwarded-for", "198.51.100.7")
                .header("x-forwarded-proto", "https")
                .body(body(""))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let echo = json(resp).await;
        let ff = echoed_header(&echo, "x-forwarded-for").unwrap();
        let proto = echoed_header(&echo, "x-forwarded-proto").unwrap();
        if believed {
            assert_eq!(ff, "198.51.100.7, 127.0.0.1");
            assert_eq!(proto, "https");
        } else {
            assert_eq!(ff, "127.0.0.1", "a pod's claim is dropped");
            assert_eq!(proto, "http");
        }
    }
}

#[tokio::test]
async fn a_trusted_tunnel_names_the_visitor_with_cf_connecting_ip_alone() {
    // cloudflared sends the visitor in CF-Connecting-IP and may send no X-Forwarded-For: the
    // service still sees the visitor first in the chain, and never the raw Cloudflare header.
    for (trusted_ip, expected) in [
        ("127.0.0.1", "198.51.100.7, 127.0.0.1"),
        ("10.9.9.9", "127.0.0.1"),
    ] {
        let ip: IpAddr = trusted_ip.parse().unwrap();
        let h = harness_with(|c| c.trusted_peers = Some(Arc::new(Only(ip)))).await;
        open_published(&h);
        let resp = send(
            h.public,
            get(HOST, "/")
                .header("cf-connecting-ip", "198.51.100.7")
                .header("x-forwarded-proto", "https")
                .body(body(""))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let echo = json(resp).await;
        assert_eq!(
            echoed_header(&echo, "x-forwarded-for").as_deref(),
            Some(expected)
        );
        assert_eq!(echoed_header(&echo, "cf-connecting-ip"), None);
    }
}

#[tokio::test]
async fn plain_http_at_the_edge_is_sent_to_https_or_refused() {
    let h = harness_with(|c| {
        c.trusted_peers = Some(Arc::new(Only("127.0.0.1".parse().unwrap())));
    })
    .await;
    open_published(&h);
    let resp = send(
        h.public,
        get(HOST, "/a/b?c=1")
            .header("x-forwarded-proto", "http")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(location(&resp), "https://demo-ada.example.com/a/b?c=1");

    let resp = send(
        h.public,
        Request::builder()
            .method("POST")
            .uri("/form")
            .header("host", HOST)
            .header("x-forwarded-proto", "http")
            .header("accept", "application/json")
            .body(body("secret=1"))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(json(resp).await["error"]["code"], "forbidden");

    // Without the trusted header the request is not from the edge at all, and goes through.
    let resp = send(h.public, get(HOST, "/").body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_probe_proves_which_gateway_answered() {
    let h = harness().await;
    let other = harness_with(|c| c.secret = b"another-secret-another-secret-0123".to_vec()).await;
    // Any hostname, known or not, on either listener.
    let resp = send(
        h.public,
        get("x7q2.apps.example.com", "/_quark/probe?nonce=abc-123")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let answer = text(resp).await;
    assert_eq!(answer, h.gw.probe_answer("abc-123"));
    assert_ne!(answer, other.gw.probe_answer("abc-123"));
    assert_ne!(answer, h.gw.probe_answer("abc-124"));
    for bad in [
        "",
        "?nonce=",
        "?nonce=a%20b",
        &format!("?nonce={}", "a".repeat(129)),
    ] {
        let resp = send(
            h.private,
            get(HOST, &format!("/_quark/probe{bad}"))
                .body(body(""))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn quark_cookies_never_reach_a_service_and_a_service_cannot_set_them() {
    let h = harness().await;
    h.routes.insert(
        HOST,
        service_route("s-demo", "demo", "ada", h.upstream.addr, Access::Open),
    );
    let resp = send(
        h.private,
        get(HOST, "/")
            .header(
                "cookie",
                "quark_session=s1; theme=dark; quark_csrf=c1; __Host-quark_session=s2; app=1",
            )
            .body(body(""))
            .unwrap(),
    )
    .await;
    let echo = json(resp).await;
    assert_eq!(
        echoed_header(&echo, "cookie").as_deref(),
        Some("theme=dark; app=1")
    );

    // The test upstream sets whatever cookies it is asked to.
    let resp = send(
        h.private,
        get(
            HOST,
            "/set-cookies?c=quark_session%3Devil%3B%20Domain%3Dexample.com&c=__Host-quark_csrf%3Dx&c=mine%3D1",
        )
        .body(body(""))
        .unwrap(),
    )
    .await;
    let set: Vec<String> = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert_eq!(set, vec!["mine=1".to_string()]);
}

struct Site;

#[async_trait]
impl OwnSite for Site {
    fn answers(&self, host: &str, listener: Listener) -> bool {
        listener.public && host == "quark.example.com"
    }

    async fn handle(&self, req: Request<GatewayBody>, client: ClientInfo) -> Response<GatewayBody> {
        let auth = req
            .headers()
            .get("authorization")
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let cookie = req
            .headers()
            .get("cookie")
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let text = format!("site {} {} {auth} {cookie}", client.ip, client.proto);
        Response::new(body(text))
    }
}

#[tokio::test]
async fn quark_own_address_is_handed_over_untouched() {
    let h = harness_with(|c| {
        c.own_site = Some(Arc::new(Site));
        c.trusted_peers = Some(Arc::new(Only("127.0.0.1".parse().unwrap())));
    })
    .await;
    let resp = send(
        h.public,
        get("quark.example.com", "/api/v1/info")
            .header("authorization", "Bearer qk_secret")
            .header("cookie", "quark_session=s1")
            .header("cf-connecting-ip", "198.51.100.7")
            .header("x-forwarded-proto", "https")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        text(resp).await,
        "site 198.51.100.7 https Bearer qk_secret quark_session=s1"
    );
    // Not on the private listener, and plain HTTP from the edge is still upgraded first.
    let resp = send(
        h.private,
        get("quark.example.com", "/").body(body("")).unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let resp = send(
        h.public,
        get("quark.example.com", "/")
            .header("x-forwarded-proto", "http")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::PERMANENT_REDIRECT);
}
