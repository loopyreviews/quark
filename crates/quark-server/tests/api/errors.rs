//! Every failure answers in the same envelope, with a useful message.

use std::time::Duration;

use axum::Router;
use axum::routing::get;
use serde_json::json;
use tower_http::catch_panic::CatchPanicLayer;

use crate::Server;

#[tokio::test]
async fn malformed_requests() {
    let s = Server::start().await;
    s.setup().await;

    let r = s
        .post("/api/v1/auth/login")
        .raw(b"{\"login\": \"ada\",", "application/json")
        .send()
        .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.code(), "invalid_request");
    assert!(
        r.message()
            .starts_with("The request body is not valid JSON"),
        "{}",
        r.message()
    );

    let r = s
        .post("/api/v1/auth/login")
        .json(json!({"login": "ada", "password": "x", "remember": true}))
        .send()
        .await;
    assert_eq!(r.status, 400);
    assert!(
        r.message().contains("unknown field `remember`"),
        "{}",
        r.message()
    );

    let r = s
        .post("/api/v1/auth/login")
        .json(json!({"login": "ada"}))
        .send()
        .await;
    assert_eq!(r.status, 400);
    assert!(
        r.message().contains("missing field `password`"),
        "{}",
        r.message()
    );

    let r = s
        .post("/api/v1/auth/login")
        .raw(b"login=ada&password=x", "application/x-www-form-urlencoded")
        .send()
        .await;
    assert_eq!(r.status, 400);
    assert!(
        r.message().contains("Content-Type: application/json"),
        "{}",
        r.message()
    );

    // A body past the limit is refused while it is still being sent, and so is a request from
    // nobody. The sender hears the answer either way, not a broken pipe, every time.
    let big = vec![b' '; 2 * 1024 * 1024];
    for _ in 0..8 {
        let r = s
            .post("/api/v1/auth/login")
            .raw(&big, "application/json")
            .send()
            .await;
        assert_eq!(r.status, 413);
        assert_eq!(r.code(), "invalid_request");
        let r = s
            .post("/api/v1/jobs")
            .raw(&big, "application/json")
            .send()
            .await;
        assert_eq!(r.status, 401);
        let r = s
            .post("/api/v1/nowhere")
            .raw(&big, "application/json")
            .send()
            .await;
        assert_eq!(r.status, 404);
    }

    let r = s
        .get("/api/v1/audit?limit=0")
        .header("authorization", "Bearer qk_x")
        .send()
        .await;
    assert_eq!(r.status, 401, "credentials are checked before the query");
}

#[tokio::test]
async fn routes_and_methods_that_do_not_exist() {
    let s = Server::start().await;
    let r = s.get("/api/v1/nothing/here").send().await;
    assert_eq!(r.status, 404);
    assert_eq!(r.code(), "not_found");
    assert!(
        r.message().contains("GET /api/v1/nothing/here"),
        "{}",
        r.message()
    );

    let r = s
        .req(hyper::Method::DELETE, "/api/v1/auth/login")
        .send()
        .await;
    assert_eq!(r.status, 405);
    assert_eq!(r.code(), "invalid_request");

    for path in ["/api", "/api/v2/x", "/api/v1/imagesx"] {
        let r = s.get(path).send().await;
        assert_eq!(r.status, 404, "{path}");
        assert_eq!(r.code(), "not_found", "{path}");
    }
}

/// A path that belongs to a part this server runs without says that the part is off, so nobody
/// goes looking for a wrong address. A part that is mounted answers for its own paths, and is
/// skipped here.
#[tokio::test]
async fn a_part_that_is_off_says_so() {
    let s = Server::start().await;
    for (path, slot) in [
        ("/api/v1/images", "registry"),
        ("/api/v1/registry/gc", "registry"),
        ("/v2/", "registry"),
        ("/api/v1/metrics/query", "metrics"),
        ("/api/v1/dashboards", "dashboards"),
        ("/api/v1/integrations", "integrations"),
        ("/api/v1/controls/c-1", "controls"),
        ("/gateway/authorize", "gateway"),
        ("/grafana/", "metrics"),
        ("/internal/prom/x", "metrics"),
        ("/metrics", "metrics"),
    ] {
        if s.state.has_module(slot) {
            continue;
        }
        let r = s.get(path).send().await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (501, "not_configured"),
            "{path}"
        );
        assert!(
            r.message().starts_with("This server does not offer "),
            "{path}: {}",
            r.message()
        );
        assert_eq!(r.json()["error"]["retryable"], false, "{path}");
    }
}

#[tokio::test]
async fn request_ids_are_echoed_or_made() {
    let s = Server::start().await;
    let r = s
        .get("/api/v1/auth/me")
        .header("x-request-id", "trace-123")
        .send()
        .await;
    assert_eq!(r.header("x-request-id"), Some("trace-123"));
    assert_eq!(r.json()["error"]["request_id"], "trace-123");
    let r = s.get("/healthz").send().await;
    assert_eq!(r.status, 200);
    assert_eq!(r.text(), "ok");
    assert_eq!(r.header("x-request-id").map(str::len), Some(16));
}

#[tokio::test]
async fn the_dashboard_falls_back_to_the_app() {
    let s = Server::start().await;
    for path in ["/", "/jobs/j-0000000000", "/invite/sometoken"] {
        let r = s.get(path).send().await;
        assert_eq!(r.status, 200, "{path}");
        assert!(r.header("content-type").unwrap().starts_with("text/html"));
        assert_eq!(r.header("cache-control"), Some("no-store, no-transform"));
    }
    let r = s.get("/assets/index-deadbeef.js").send().await;
    assert_eq!(r.status, 404, "a missing hashed asset is not the app");
    let r = s.post("/jobs").send().await;
    assert_eq!(r.status, 405);
    if !quark_server::web::built() {
        assert!(s.get("/").send().await.text().contains("not built"));
    }
}

#[tokio::test]
async fn the_docs_are_never_the_app() {
    let s = Server::start().await;
    let r = s.get("/docs").send().await;
    assert_eq!(r.status, 200);
    assert!(r.header("content-type").unwrap().starts_with("text/html"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert!(
        r.header("content-security-policy")
            .unwrap()
            .contains("script-src 'self'")
    );
    let dashboard = s.get("/").send().await.text();
    let r = s.get("/docs/no-such-page").send().await;
    assert_eq!(r.status, 404);
    assert_ne!(r.text(), dashboard, "an unknown docs page is not the app");
    let r = s.post("/docs").send().await;
    assert_eq!(r.status, 405);
    if quark_server::web::docs_built() {
        let r = s.get("/docs/?a=1").send().await;
        assert_eq!(r.status, 308);
        assert_eq!(r.header("location"), Some("/docs?a=1"));
    } else {
        assert!(s.get("/docs").send().await.text().contains("not built"));
    }
}

#[tokio::test]
async fn probes() {
    let s = Server::start().await;
    assert_eq!(s.get("/healthz").send().await.text(), "ok");
    assert_eq!(s.get("/readyz").send().await.text(), "ok");
    s.cluster.fail_next(
        quark_kube::Operation::Health,
        quark_kube::ClusterError::Unavailable("the API server is restarting".into()),
    );
    let r = s.get("/readyz").send().await;
    assert_eq!(r.status, 503);
    assert_eq!(r.code(), "unavailable");
    assert_eq!(r.json()["error"]["retryable"], true);
    // The failure was one call; the cluster answers again.
    assert_eq!(s.get("/readyz").send().await.status, 200);
}

#[tokio::test]
async fn panics_become_internal_errors() {
    let app = Router::new()
        .route("/boom", get(|| async { panic!("the secret detail") }))
        .layer(CatchPanicLayer::custom(
            quark_server::middleware::panic_response,
        ))
        .layer(axum::middleware::from_fn(
            quark_server::middleware::request_context,
        ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
        .build_http::<http_body_util::Full<hyper::body::Bytes>>();
    let resp = client
        .get(format!("http://{addr}/boom").parse().unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), 500);
    let id = resp.headers()["x-request-id"].to_str().unwrap().to_string();
    let body = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["error"]["code"], "internal");
    assert_eq!(v["error"]["request_id"], id.as_str());
    assert!(!String::from_utf8_lossy(&body).contains("secret detail"));
}

#[tokio::test]
async fn shutdown_ends_streams_and_stops_the_server() {
    let mut s = Server::start().await;
    let ada = s.setup().await;
    let mut events = s.get("/api/v1/events").session(&ada).stream().await;
    assert_eq!(events.status, 200);
    s.stop();
    assert!(events.ends_within(Duration::from_secs(5)).await);
    let handle = s.handle.take().unwrap();
    let done = tokio::time::timeout(Duration::from_secs(5), handle).await;
    assert!(
        matches!(done, Ok(Ok(Ok(())))),
        "the server stops once the stream has ended"
    );
    assert!(s.state.is_shutting_down());
}
