//! Proxying: plain requests, streams both ways, server-sent events, WebSockets, header hygiene,
//! failing upstreams, status pages, and the forwarding core used on its own.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use common::*;
use futures::{SinkExt, StreamExt};
use http::{HeaderValue, Request, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, StreamBody};
use quark_gateway::*;
use quark_model::service::{Access, ServiceState};
use tokio_tungstenite::tungstenite::Message;

const HOST: &str = "demo-ada.example.com";

fn open_service(h: &Harness) {
    h.routes.insert(
        HOST,
        service_route("s-demo", "demo", "ada", h.upstream.addr, Access::Open),
    );
}

#[tokio::test]
async fn plain_requests_pass_through_with_method_path_query_and_body() {
    let h = harness().await;
    open_service(&h);
    let resp = send(
        h.private,
        Request::builder()
            .method("PUT")
            .uri("/api/items/7?x=1&y=%20two")
            .header("host", HOST)
            .header("content-type", "application/json")
            .body(body(r#"{"a":1}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let echo = json(resp).await;
    assert_eq!(echo["method"], "PUT");
    assert_eq!(echo["uri"], "/api/items/7?x=1&y=%20two");
    assert_eq!(echo["body"], r#"{"a":1}"#);
    assert_eq!(echoed_header(&echo, "host").as_deref(), Some(HOST));
}

#[tokio::test]
async fn host_headers_with_ports_and_mixed_case_resolve() {
    let h = harness().await;
    open_service(&h);
    for host in [
        "Demo-Ada.Example.COM:8081",
        "demo-ada.example.com.",
        "DEMO-ADA.EXAMPLE.COM",
    ] {
        let resp = send(h.private, get(host, "/").body(body("")).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::OK, "{host}");
        let echo = json(resp).await;
        assert_eq!(
            echoed_header(&echo, "x-forwarded-host").as_deref(),
            Some(host)
        );
    }
}

#[tokio::test]
async fn large_bodies_stream_both_ways_without_buffering() {
    let h = harness().await;
    open_service(&h);

    // Download: 48 MiB arrive intact.
    let n: u64 = 48 * 1024 * 1024;
    let resp = send(
        h.private,
        get(HOST, &format!("/download?bytes={n}"))
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut got = 0u64;
    let mut b = resp.into_body();
    while let Some(frame) = b.frame().await {
        if let Ok(data) = frame.unwrap().into_data() {
            got += data.len() as u64;
        }
    }
    assert_eq!(got, n);

    // A download's first part arrives before the upstream has produced the rest.
    let resp = send(h.private, get(HOST, "/gated").body(body("")).unwrap()).await;
    let mut b = resp.into_body();
    let first = tokio::time::timeout(Duration::from_secs(3), b.frame())
        .await
        .expect("the first chunk was held back")
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    assert_eq!(&first[..], b"first;");
    h.upstream.state.gate.notify_one();
    let rest = b.collect().await.unwrap().to_bytes();
    assert_eq!(&rest[..], b"second");

    // Upload: the upstream sees the first chunk before the client has sent the second.
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, BoxError>>(4);
    let stream = tokio_stream_from(rx);
    let upload_body = StreamBody::new(stream).boxed_unsync();
    let gw_addr = h.private;
    let req = Request::builder()
        .method("POST")
        .uri("/upload")
        .header("host", HOST)
        .body(upload_body)
        .unwrap();
    let pending = tokio::spawn(async move { json(send(gw_addr, req).await).await });
    let chunk = vec![7u8; 1024 * 1024];
    tx.send(Ok(Frame::data(Bytes::from(chunk.clone()))))
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(3),
        h.upstream.state.first_chunk.notified(),
    )
    .await
    .expect("the upload was buffered instead of streamed");
    for _ in 0..31 {
        tx.send(Ok(Frame::data(Bytes::from(chunk.clone()))))
            .await
            .unwrap();
    }
    drop(tx);
    let result = pending.await.unwrap();
    assert_eq!(result["bytes"], 32 * 1024 * 1024);
    assert_eq!(result["sum"], 32u64 * 1024 * 1024 * 7);
}

fn tokio_stream_from(
    mut rx: tokio::sync::mpsc::Receiver<Result<Frame<Bytes>, BoxError>>,
) -> impl futures::Stream<Item = Result<Frame<Bytes>, BoxError>> + Send + 'static {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

#[tokio::test]
async fn server_sent_events_arrive_one_by_one() {
    let h = harness().await;
    open_service(&h);
    let resp = send(
        h.private,
        get(HOST, "/sse")
            .header("accept", "text/event-stream")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.headers()["content-type"], "text/event-stream");
    let mut b = resp.into_body();
    let first = tokio::time::timeout(Duration::from_secs(3), b.frame())
        .await
        .expect("the first event did not arrive on its own")
        .unwrap()
        .unwrap();
    assert_eq!(
        first.into_data().unwrap(),
        Bytes::from_static(b"data: one\n\n")
    );
    h.upstream.state.gate.notify_one();
    let second = tokio::time::timeout(Duration::from_secs(3), b.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        second.into_data().unwrap(),
        Bytes::from_static(b"data: two\n\n")
    );
}

#[tokio::test]
async fn websockets_pass_through() {
    let h = harness().await;
    open_service(&h);
    let stream = tokio::net::TcpStream::connect(h.private).await.unwrap();
    let (mut ws, resp) = tokio_tungstenite::client_async(format!("ws://{HOST}/ws"), stream)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SWITCHING_PROTOCOLS);
    ws.send(Message::Text("hello".into())).await.unwrap();
    let reply = ws.next().await.unwrap().unwrap();
    assert_eq!(reply, Message::Text("echo: hello".into()));
    ws.send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    assert_eq!(
        ws.next().await.unwrap().unwrap(),
        Message::Binary(vec![1, 2, 3].into())
    );
    ws.close(None).await.unwrap();
}

#[tokio::test]
async fn idle_websockets_are_closed() {
    let h = harness_with(|c| c.forward.upgrade_idle_timeout = Duration::from_millis(300)).await;
    open_service(&h);
    let stream = tokio::net::TcpStream::connect(h.private).await.unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(format!("ws://{HOST}/ws"), stream)
        .await
        .unwrap();
    ws.send(Message::Text("still here".into())).await.unwrap();
    assert!(ws.next().await.unwrap().is_ok());
    let end = tokio::time::timeout(Duration::from_secs(3), ws.next()).await;
    match end {
        Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => {}
        other => panic!("the idle connection stayed open: {other:?}"),
    }
}

#[tokio::test]
async fn header_hygiene_on_the_private_listener() {
    let h = harness().await;
    h.routes.insert(
        HOST,
        service_route(
            "s-demo",
            "demo",
            "ada",
            h.upstream.addr,
            Access::Quark {
                users: vec!["grace".into()],
            },
        ),
    );
    h.identity.add_token("qk_grace_token", "grace");
    let resp = send(
        h.private,
        get(HOST, "/")
            .header("authorization", "Bearer qk_grace_token")
            .header("connection", "keep-alive, X-Hop")
            .header("x-hop", "1")
            .header("keep-alive", "timeout=5")
            .header("te", "trailers")
            .header("proxy-authorization", "Basic eA==")
            .header("x-quark-user", "mallory")
            .header("X-Quark-Admin", "true")
            .header("x-forwarded-for", "198.51.100.66")
            .header("x-forwarded-proto", "https")
            .header("forwarded", "for=198.51.100.66")
            .header("cookie", "app=1; quark_gateway=whatever; theme=dark")
            .header("x-custom", "kept")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let echo = json(resp).await;
    for gone in [
        "x-hop",
        "keep-alive",
        "te",
        "proxy-authorization",
        "x-quark-admin",
        "forwarded",
        "authorization",
    ] {
        assert!(
            echoed_header(&echo, gone).is_none(),
            "{gone} reached the upstream: {echo}"
        );
    }
    assert_eq!(
        echoed_header(&echo, "x-quark-user").as_deref(),
        Some("grace")
    );
    assert_eq!(
        echoed_header(&echo, "x-forwarded-for").as_deref(),
        Some("127.0.0.1")
    );
    assert_eq!(
        echoed_header(&echo, "x-forwarded-proto").as_deref(),
        Some("http")
    );
    assert_eq!(
        echoed_header(&echo, "x-forwarded-host").as_deref(),
        Some(HOST)
    );
    assert_eq!(
        echoed_header(&echo, "cookie").as_deref(),
        Some("app=1; theme=dark")
    );
    assert_eq!(echoed_header(&echo, "x-custom").as_deref(), Some("kept"));
}

#[tokio::test]
async fn the_public_listener_trusts_the_tunnels_forwarding_headers() {
    let h = harness().await;
    let mut route = service_route("s-demo", "demo", "ada", h.upstream.addr, Access::Open);
    route.published = true;
    h.routes.insert(HOST, route);
    let resp = send(
        h.public,
        get(HOST, "/")
            .header("x-forwarded-for", "203.0.113.9")
            .header("x-forwarded-proto", "https")
            .header("cf-connecting-ip", "203.0.113.9")
            .header("x-quark-user", "mallory")
            .body(body(""))
            .unwrap(),
    )
    .await;
    let echo = json(resp).await;
    assert_eq!(
        echoed_header(&echo, "x-forwarded-for").as_deref(),
        Some("203.0.113.9, 127.0.0.1")
    );
    assert_eq!(
        echoed_header(&echo, "x-forwarded-proto").as_deref(),
        Some("https")
    );
    assert!(
        echoed_header(&echo, "x-quark-user").is_none(),
        "an open route has no user"
    );
}

#[tokio::test]
async fn upstream_cookies_are_kept_except_the_gateways_own() {
    let h = harness().await;
    open_service(&h);
    let resp = send(h.private, get(HOST, "/cookies").body(body("")).unwrap()).await;
    let cookies: Vec<&str> = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect();
    assert_eq!(cookies, vec!["app=1; Path=/"]);
    assert!(resp.headers().get("x-upstream-hop").is_none());
    assert!(resp.headers().get("keep-alive").is_none());
}

#[tokio::test]
async fn gateway_paths_are_never_proxied() {
    let h = harness().await;
    open_service(&h);
    for path in ["/_quark/anything", "/_quark/state", "/_quark/action"] {
        let resp = send(h.private, get(HOST, path).body(body("")).unwrap()).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(h.upstream.state.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_upstream_that_is_down_gets_a_502_page_or_json() {
    let h = harness().await;
    let port = dead_port().await;
    let mut r = service_route("s-demo", "demo", "ada", h.upstream.addr, Access::Open);
    r.target = RouteTarget::Service {
        upstream: UpstreamAddr {
            host: "127.0.0.1".into(),
            port,
        },
        state: ServiceState::Running,
    };
    h.routes.insert(HOST, r);
    let resp = send(h.private, html(get(HOST, "/")).body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    assert!(text(resp).await.contains("demo did not answer."));
    let resp = send(
        h.private,
        get(HOST, "/api")
            .header("accept", "application/json")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    let err = json(resp).await;
    assert_eq!(err["error"]["code"], "unavailable");
    assert_eq!(err["error"]["retryable"], true);
}

#[tokio::test]
async fn an_upstream_that_dies_mid_response_cuts_the_client_off() {
    let h = harness().await;
    let dying = dying_upstream().await;
    h.routes.insert(
        HOST,
        service_route("s-demo", "demo", "ada", dying, Access::Open),
    );
    let resp = send(h.private, get(HOST, "/").body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let result = tokio::time::timeout(Duration::from_secs(5), resp.into_body().collect()).await;
    assert!(
        matches!(result, Ok(Err(_))),
        "the client must see an error, not a complete short body"
    );
}

#[tokio::test]
async fn quiet_upstreams_hit_the_idle_timeout() {
    let h = harness_with(|c| c.forward.idle_timeout = Duration::from_millis(300)).await;
    open_service(&h);
    // The gated stream sends its first chunk and then nothing.
    let resp = send(h.private, get(HOST, "/gated").body(body("")).unwrap()).await;
    let mut b = resp.into_body();
    assert!(b.frame().await.unwrap().is_ok());
    let next = tokio::time::timeout(Duration::from_secs(3), b.frame())
        .await
        .unwrap();
    assert!(matches!(next, Some(Err(_)) | None), "{next:?}");
}

#[tokio::test]
async fn state_pages_have_the_right_status() {
    let h = harness().await;
    open_service(&h);
    let cases = [
        (
            ServiceState::Deploying,
            StatusCode::SERVICE_UNAVAILABLE,
            "is starting",
        ),
        (
            ServiceState::Stopped,
            StatusCode::SERVICE_UNAVAILABLE,
            "is stopped",
        ),
        (
            ServiceState::Suspended,
            StatusCode::SERVICE_UNAVAILABLE,
            "is paused",
        ),
        (ServiceState::Expired, StatusCode::GONE, "has ended"),
        (
            ServiceState::Failed,
            StatusCode::BAD_GATEWAY,
            "could not start",
        ),
    ];
    for (state, status, words) in cases {
        h.routes.update(HOST, |r| {
            if let RouteTarget::Service { state: s, .. } = &mut r.target {
                *s = state;
            }
        });
        let resp = send(h.private, html(get(HOST, "/")).body(body("")).unwrap()).await;
        assert_eq!(resp.status(), status, "{state:?}");
        let starting = state == ServiceState::Deploying;
        assert_eq!(
            resp.headers().get("retry-after").is_some(),
            starting,
            "{state:?}"
        );
        let page = text(resp).await;
        assert!(page.contains(words), "{state:?}: {page}");
        assert!(page.starts_with("<!doctype html>"));
        assert_eq!(page.contains("http-equiv=\"refresh\""), starting);
    }
    assert_eq!(h.upstream.state.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unknown_hosts_get_404_and_a_failing_store_503() {
    let h = harness().await;
    let resp = send(
        h.private,
        html(get("nope.example.com", "/")).body(body("")).unwrap(),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(text(resp).await.contains("Nothing is here."));
    let resp = send(
        h.private,
        get("nope.example.com", "/")
            .header("accept", "application/json")
            .body(body(""))
            .unwrap(),
    )
    .await;
    assert_eq!(json(resp).await["error"]["code"], "not_found");

    h.routes.set_failing(true);
    let resp = send(h.private, get(HOST, "/").body(body("")).unwrap()).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn metrics_count_requests_per_route() {
    let h = harness().await;
    open_service(&h);
    for _ in 0..3 {
        send(h.private, get(HOST, "/").body(body("")).unwrap()).await;
    }
    h.routes.update(HOST, |r| {
        if let RouteTarget::Service { state, .. } = &mut r.target {
            *state = ServiceState::Stopped;
        }
    });
    send(h.private, get(HOST, "/").body(body("")).unwrap()).await;
    send(
        h.private,
        get("nope.example.com", "/").body(body("")).unwrap(),
    )
    .await;
    let text = h.gw.metrics_text();
    let labels = r#"quark_owner="ada",quark_kind="service",quark_id="s-demo",quark_name="demo""#;
    assert!(
        text.contains(&format!(
            "quark_gateway_requests_total{{{labels},status_class=\"2xx\"}} 3"
        )),
        "{text}"
    );
    assert!(text.contains(&format!(
        "quark_gateway_requests_total{{{labels},status_class=\"5xx\"}} 1"
    )));
    assert!(text.contains(&format!(
        "quark_gateway_request_duration_seconds_count{{{labels}}} 4"
    )));
    assert!(!text.contains("nope"), "unknown hostnames make no series");
}

/// The forwarding core on its own, the way the server puts Grafana under `/grafana/`.
#[tokio::test]
async fn the_forwarding_core_works_outside_the_gateway() {
    let up = upstream().await;
    let forwarder = Arc::new(Forwarder::new(ForwarderConfig::default()));
    let target = Upstream::http("127.0.0.1", up.addr.port()).strip_prefix("/grafana");
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let forwarder = forwarder.clone();
        let target = target.clone();
        async move {
            let mut options = ForwardOptions {
                remove_headers: vec![http::HeaderName::from_static("x-webauth-user")],
                remove_cookies: vec!["quark_session".into()],
                protect_cookies: vec!["quark_session".into()],
                ..ForwardOptions::default()
            };
            options
                .set_headers
                .insert("x-webauth-user", HeaderValue::from_static("ada"));
            let client =
                ClientInfo::direct("192.0.2.7".parse().unwrap(), "https", "quark.example.com");
            match forwarder.forward(req, &target, &client, &options).await {
                Ok(resp) => axum::response::IntoResponse::into_response(resp),
                Err(e) => axum::response::IntoResponse::into_response((
                    StatusCode::BAD_GATEWAY,
                    e.to_string(),
                )),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let resp = send(
        addr,
        get("quark.example.com", "/grafana/api/dashboards?x=1")
            .header("x-webauth-user", "admin")
            .header("cookie", "quark_session=secret; grafana_session=g")
            .body(body(""))
            .unwrap(),
    )
    .await;
    let echo = json(resp).await;
    assert_eq!(echo["uri"], "/api/dashboards?x=1");
    assert_eq!(
        echoed_header(&echo, "x-webauth-user").as_deref(),
        Some("ada")
    );
    assert_eq!(
        echoed_header(&echo, "cookie").as_deref(),
        Some("grafana_session=g")
    );
    assert_eq!(
        echoed_header(&echo, "x-forwarded-for").as_deref(),
        Some("192.0.2.7")
    );
    assert_eq!(
        echoed_header(&echo, "x-forwarded-proto").as_deref(),
        Some("https")
    );

    let resp = send(
        addr,
        get("quark.example.com", "/grafana").body(body("")).unwrap(),
    )
    .await;
    assert_eq!(json(resp).await["uri"], "/");

    // Upgrades work through it too, as Grafana Live needs.
    let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async("ws://quark.example.com/grafana/ws", stream)
        .await
        .unwrap();
    ws.send(Message::Text("live".into())).await.unwrap();
    assert_eq!(
        ws.next().await.unwrap().unwrap(),
        Message::Text("echo: live".into())
    );

    // And a backend that is down is an error the caller can answer as it likes.
    let dead = Upstream::http("127.0.0.1", dead_port().await);
    let f = Forwarder::new(ForwarderConfig::default());
    let req = Request::builder().uri("/").body(body("")).unwrap();
    let err = f
        .forward(
            req,
            &dead,
            &ClientInfo::direct("127.0.0.1".parse().unwrap(), "http", "x"),
            &ForwardOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ForwardError::Connect(_)), "{err:?}");
}
