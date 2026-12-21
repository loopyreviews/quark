//! Quark's own address through the public gateway: the dashboard, the API with a session and
//! with a token, `/v2/` with its credentials, a stream, an upgraded connection, and no service
//! taking the address.

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// A server whose dashboard address falls under a ready platform domain.
async fn covered() -> (Edge, Session) {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let d = declare(&e, &ada, "zone", "example.com", "platform").await;
    assert_eq!(d["status"], "ready", "{d}");
    e.refresh().await;
    assert!(e.ex.own_site.active());
    (e, ada)
}

#[tokio::test]
async fn the_dashboard_and_the_api_answer_on_the_public_gateway() {
    let (e, ada) = covered().await;

    let direct = e.api(Method::GET, "/").send().await;
    let via = e.public(Method::GET, BASE_HOST, "/").send().await;
    assert_eq!(via.status, 200, "{}", via.text());
    assert_eq!(via.body, direct.body, "the dashboard's index, untouched");

    // A session cookie and the CSRF header reach Quark as sent, for reads and for writes. At
    // its own address the dashboard is on HTTPS, so the cookies have the names bound to it.
    let r = e
        .public(Method::GET, BASE_HOST, "/api/v1/auth/me")
        .host_session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["user"]["username"], "ada", "{}", r.text());
    // Under the plain names, which a neighbouring page could plant, it is no session here,
    // also when the gateway cannot tell how the visitor came.
    let r = e
        .public(Method::GET, BASE_HOST, "/api/v1/auth/me")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 401, "{}", r.text());
    let r = e
        .public(Method::POST, BASE_HOST, "/api/v1/tokens")
        .host_session(&ada)
        .json(json!({"name": "through-the-edge"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let token = r.json()["secret"].as_str().unwrap().to_string();
    // An API token in Authorization too.
    let r = e
        .public(Method::GET, BASE_HOST, "/api/v1/auth/me")
        .bearer(&token)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());

    // `/v2/` keeps its Authorization: Quark itself answers, exactly as it does directly.
    let direct = e
        .api(Method::GET, "/v2/")
        .header("authorization", "Basic YWRhOnNlY3JldA==")
        .send()
        .await;
    let via = e
        .public(Method::GET, BASE_HOST, "/v2/")
        .header("authorization", "Basic YWRhOnNlY3JldA==")
        .send()
        .await;
    assert_eq!(via.status, direct.status);
    assert!(
        via.header("x-request-id").is_some(),
        "Quark answered, not the gateway"
    );

    // Not on the private listener, and never counted as a published hostname.
    let r = e.private(Method::GET, BASE_HOST, "/").send().await;
    assert_eq!(r.status, 404);
    let list = e
        .api(Method::GET, "/api/v1/integrations")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(list[0]["hostnames"], 0);
}

#[tokio::test]
async fn the_dashboard_answers_whatever_the_integration_s_status() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let d = declare(&e, &ada, "zone", "example.com", "platform").await;
    let id = d["id"].as_str().unwrap().to_string();
    // Its last check found something wrong: it is no longer offered for publishing.
    e.ex.health
        .update(&id, |f| f.setup = Some("The token was refused.".into()));
    quark_server::exposure::health::settle(&e.state, &id)
        .await
        .unwrap();
    let v = e
        .api(Method::GET, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["status"], "error", "{v}");
    e.refresh().await;
    // People are still on their way to the dashboard through it, and are still answered.
    assert!(e.ex.own_site.active());
    let r = e.public(Method::GET, BASE_HOST, "/").send().await;
    assert_eq!(r.status, 200, "{}", r.text());
}

#[tokio::test]
async fn streams_pass_through_without_buffering() {
    let (e, ada) = covered().await;
    let resp = e
        .public(Method::GET, BASE_HOST, "/api/v1/events")
        .host_session(&ada)
        .open()
        .await;
    assert_eq!(resp.status(), 200);
    let mut body = resp.into_body();
    // Something happens after the stream opened; it arrives while the stream stays open.
    let r = e
        .api(Method::POST, "/api/v1/services")
        .session(&ada)
        .json(web("demo"))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let mut seen = String::new();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame.unwrap().into_data() {
                seen.push_str(&String::from_utf8_lossy(&data));
                if seen.contains("services") {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(found, Ok(true), "{seen}");
}

#[tokio::test]
async fn an_upgraded_connection_reaches_quark() {
    let e = Edge::start().await;
    // Quark has no upgrading route of its own yet, so this one stands in for it: whatever
    // answers Quark's address gets the connection itself.
    async fn echo(mut req: AxRequest) -> axum::response::Response {
        let on = hyper::upgrade::on(&mut req);
        tokio::spawn(async move {
            if let Ok(up) = on.await {
                let mut io = hyper_util::rt::TokioIo::new(up);
                let mut buf = [0u8; 4];
                if io.read_exact(&mut buf).await.is_ok() {
                    let _ = io.write_all(&buf).await;
                }
            }
        });
        axum::response::Response::builder()
            .status(101)
            .header("connection", "upgrade")
            .header("upgrade", "websocket")
            .body(axum::body::Body::empty())
            .unwrap()
    }
    e.ex.set_own_router(Router::new().route("/ws", axum::routing::get(echo)));
    let ada = e.setup().await;
    declare(&e, &ada, "zone", "example.com", "platform").await;
    e.refresh().await;

    let mut s = tokio::net::TcpStream::connect(e.public).await.unwrap();
    s.write_all(
        format!("GET /ws HTTP/1.1\r\nHost: {BASE_HOST}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n")
            .as_bytes(),
    )
    .await
    .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut byte).await.unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    s.write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut back))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&back, b"ping");
}

#[tokio::test]
async fn no_service_or_control_takes_quarks_address() {
    let (e, ada) = covered().await;
    for host in [BASE_HOST, "QUARK.example.com"] {
        let mut spec = web("thief");
        spec["expose"] = json!({"public": true, "hostname": host});
        let r = e
            .api(Method::POST, "/api/v1/services")
            .session(&ada)
            .json(spec)
            .send()
            .await;
        assert_eq!(r.status, 422, "{}", r.text());
        assert!(r.text().contains("is Quark's own address"), "{}", r.text());
    }
    // The registry's names are Quark's as well.
    let push = e.state.config.registry.push_host.clone();
    let host = push.split(':').next().unwrap().to_string();
    if host.ends_with(".example.com") {
        let mut spec = web("thief");
        spec["expose"] = json!({"public": true, "hostname": host});
        let r = e
            .api(Method::POST, "/api/v1/services")
            .session(&ada)
            .json(spec)
            .send()
            .await;
        assert_eq!(r.status, 422, "{}", r.text());
    }
}

#[tokio::test]
async fn the_address_is_only_handed_over_to_the_platform_s_domain() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    // Not covered by anything: the public gateway does not know it.
    let r = e.public(Method::GET, BASE_HOST, "/").send().await;
    assert_eq!(r.status, 404);
    // A user's own domain may not carry it: whoever owns that tunnel would stand in front of
    // the dashboard.
    for domain in ["example.com", BASE_HOST] {
        let r = e
            .api(Method::POST, "/api/v1/integrations/domain")
            .session(&ada)
            .json(json!({"name": "mine", "domain": domain}))
            .send()
            .await;
        assert_eq!(r.status, 422, "{domain}: {}", r.text());
        let v = r.violations();
        assert!(
            v.iter()
                .any(|(f, c, m)| f == "domain" && c == "domain_reserved" && m.contains(BASE_HOST)),
            "{domain}: {v:?}"
        );
    }
    e.refresh().await;
    assert!(!e.ex.own_site.active());
    // A neighbour of it is theirs to have, and still hands nothing over.
    declare(&e, &ada, "mine", "apps.example.com", "user").await;
    e.refresh().await;
    assert!(!e.ex.own_site.active());
    let r = e.public(Method::GET, BASE_HOST, "/").send().await;
    assert_eq!(r.status, 404);
    declare(&e, &ada, "zone", "quark.example.com", "platform").await;
    e.refresh().await;
    let r = e.public(Method::GET, BASE_HOST, "/").send().await;
    assert_eq!(r.status, 200);
}
