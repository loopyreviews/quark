//! Forwarding headers on the public gateway: believed from the platform's connectors and from
//! `QUARK_TRUSTED_PROXIES`, from a user's own connector for that user's own names only, ignored
//! from anyone else, and what the audit log and the sign-in limits then see. Plain HTTP at the
//! edge goes to HTTPS.

use super::*;

const VISITOR: &str = "198.51.100.7";

async fn failed_login_ip(e: &Edge, from: Option<&str>) -> Option<String> {
    let mut req = e
        .public(Method::POST, BASE_HOST, "/api/v1/auth/login")
        .json(json!({"login": "nobody", "password": "wrong password"}));
    if let Some(ip) = from {
        req = req
            .header("cf-connecting-ip", ip)
            .header("x-forwarded-for", ip)
            .header("x-forwarded-proto", "https");
    }
    let r = req.send().await;
    assert_eq!(r.status, 401, "{}", r.text());
    e.last_audit("auth.login").await.ip
}

#[tokio::test]
async fn headers_from_anyone_are_ignored_and_from_a_connector_believed() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    // The platform's domain, carried by a tunnel whose connector Quark runs.
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain?scope=platform")
        .session(&ada)
        .json(json!({"name": "zone", "domain": "example.com", "tunnel_token": "eyJ-zone"}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    e.run_connectors("10.20.30.40").await;
    e.refresh().await;
    assert!(e.ex.own_site.active());

    // The test client is not a connector: its headers are ignored and it is the visitor.
    assert_eq!(
        failed_login_ip(&e, Some(VISITOR)).await.as_deref(),
        Some("127.0.0.1")
    );
    // Plain HTTP claimed by someone untrusted is not redirected either.
    let r = e
        .public(Method::GET, BASE_HOST, "/")
        .header("x-forwarded-proto", "http")
        .send()
        .await;
    assert_eq!(r.status, 200);

    // Now the connector runs at the test client's address: its headers are believed.
    e.run_connectors("127.0.0.1").await;
    assert_eq!(
        failed_login_ip(&e, Some(VISITOR)).await.as_deref(),
        Some(VISITOR)
    );
}

#[tokio::test]
async fn a_user_s_own_tunnel_says_who_visits_its_own_names_only() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    // The platform's domain has no connector of Quark's. Ada's own domain is behind a tunnel
    // whose connector Quark runs for her, and what that tunnel sends is hers to decide.
    declare(&e, &ada, "zone", "example.com", "platform").await;
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain")
        .session(&ada)
        .json(json!({"name": "mine", "domain": "apps.example.org", "tunnel_token": "eyJ-own"}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    // Her connector runs at the test client's address, so every request below comes from it.
    e.run_connectors("127.0.0.1").await;
    e.refresh().await;
    assert!(e.ex.own_site.active());

    let up = upstream().await;
    let mut spec = web("mine");
    spec["expose"] = json!({"public": true, "access": {"mode": "open"}});
    let svc = e.running_service(&ada, "ada", spec, up).await;
    assert!(
        svc["urls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["url"] == "https://mine-ada.apps.example.org"),
        "{svc}"
    );
    let mut spec = web("shared");
    spec["expose"] =
        json!({"public": true, "hostname": "shared.example.com", "access": {"mode": "open"}});
    e.running_service(&ada, "ada", spec, up).await;

    let seen = |host: &'static str| {
        let e = &e;
        async move {
            let r = e
                .public(Method::GET, host, "/")
                .header("cf-connecting-ip", VISITOR)
                .header("x-forwarded-proto", "https")
                .send()
                .await;
            assert_eq!(r.status, 200, "{host}: {}", r.text());
            r.json()["headers"].clone()
        }
    };
    // Under her own domain it is believed: the service sees the visitor.
    let h = seen("mine-ada.apps.example.org").await;
    assert_eq!(h["x-forwarded-for"], format!("{VISITOR}, 127.0.0.1"), "{h}");
    assert_eq!(h["x-forwarded-proto"], "https", "{h}");
    // On a name of the platform's it is anyone: the visitor is the connector itself.
    let h = seen("shared.example.com").await;
    assert_eq!(h["x-forwarded-for"], "127.0.0.1", "{h}");
    assert_eq!(h["x-forwarded-proto"], "http", "{h}");
    // And on the dashboard's, so it cannot hide guesses at a password behind made-up visitors.
    assert_eq!(
        failed_login_ip(&e, Some(VISITOR)).await.as_deref(),
        Some("127.0.0.1")
    );
}

#[tokio::test]
async fn trusted_ranges_are_believed_and_limits_see_the_visitor() {
    let e = Edge::start_with(|c| {
        c.gateway.trusted_proxies = vec!["127.0.0.0/8".parse().unwrap()];
    })
    .await;
    let ada = e.setup().await;
    declare(&e, &ada, "zone", "example.com", "platform").await;
    e.refresh().await;
    assert_eq!(
        failed_login_ip(&e, Some(VISITOR)).await.as_deref(),
        Some(VISITOR)
    );

    // One visitor guessing is limited; another visitor behind the same edge is not.
    let mut limited = false;
    for i in 0..40 {
        let r = e
            .public(Method::POST, BASE_HOST, "/api/v1/auth/login")
            .header("cf-connecting-ip", VISITOR)
            .header("x-forwarded-proto", "https")
            .json(json!({"login": format!("nobody{i}"), "password": "wrong"}))
            .send()
            .await;
        if r.status == 429 {
            limited = true;
            break;
        }
    }
    assert!(limited, "guessing from one address is limited");
    let r = e
        .public(Method::POST, BASE_HOST, "/api/v1/auth/login")
        .header("cf-connecting-ip", "198.51.100.8")
        .header("x-forwarded-proto", "https")
        .json(json!({"login": "someone", "password": "wrong"}))
        .send()
        .await;
    assert_eq!(r.status, 401, "{}", r.text());
}

#[tokio::test]
async fn plain_http_at_the_edge_goes_to_https() {
    let e = Edge::start_with(|c| {
        c.gateway.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
    })
    .await;
    let ada = e.setup().await;
    declare(&e, &ada, "zone", "example.com", "platform").await;
    let up = upstream().await;
    let mut spec = web("demo");
    spec["expose"] = json!({"public": true, "access": {"mode": "open"}});
    e.running_service(&ada, "ada", spec, up).await;

    for host in [BASE_HOST, "demo-ada.example.com"] {
        let r = e
            .public(Method::GET, host, "/a/b?c=d")
            .header("x-forwarded-proto", "http")
            .send()
            .await;
        assert_eq!(r.status, 308, "{host}: {}", r.text());
        assert_eq!(r.location(), format!("https://{host}/a/b?c=d"));
        let r = e
            .public(Method::POST, host, "/a")
            .header("x-forwarded-proto", "http")
            .send()
            .await;
        assert_eq!(r.status, 403, "{host}: {}", r.text());
        let r = e
            .public(Method::GET, host, "/")
            .header("x-forwarded-proto", "https")
            .send()
            .await;
        assert_eq!(r.status, 200, "{host}: {}", r.text());
    }
    // The service sees the visitor's scheme and address as the gateway decided them.
    let r = e
        .public(Method::GET, "demo-ada.example.com", "/")
        .header("x-forwarded-proto", "https")
        .header("cf-connecting-ip", VISITOR)
        .send()
        .await;
    let seen = r.json();
    assert_eq!(seen["headers"]["x-forwarded-proto"], "https");
    // The visitor first, then each proxy on the way.
    assert_eq!(
        seen["headers"]["x-forwarded-for"],
        format!("{VISITOR}, 127.0.0.1"),
        "{seen}"
    );
    assert!(seen["headers"].get("cf-connecting-ip").is_none(), "{seen}");
}
