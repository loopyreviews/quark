//! Domains whose route was made outside Quark: with and without a tunnel token, publishing,
//! overlaps, deletion while in use, and the probe's outcomes against local stand-ins.

use super::*;

#[tokio::test]
async fn a_domain_without_a_token_runs_nothing_and_publishes() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let d = declare(&e, &ada, "outside", "apps.example.org", "user").await;
    let id = d["id"].as_str().unwrap().to_string();
    assert_eq!(d["kind"], "domain");
    assert_eq!(d["connector"], false);
    assert_eq!(d["status"], "ready", "the probe reached this Quark: {d}");
    assert!(d.get("tunnel_id").is_none() && d.get("zone").is_none());
    assert!(e.connectors().await.is_empty());

    let up = upstream().await;
    let mut spec = web("demo");
    spec["expose"] = json!({"public": true, "access": {"mode": "open"}});
    let svc = e.running_service(&ada, "ada", spec, up).await;
    assert!(
        svc["urls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["url"] == "https://demo-ada.apps.example.org"),
        "{svc}"
    );
    let r = e
        .public(Method::GET, "demo-ada.apps.example.org", "/")
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = e
        .api(Method::GET, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["hostnames"], 1);

    let r = e
        .api(Method::DELETE, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 409, "{}", r.text());
    e.api(Method::DELETE, "/api/v1/services/demo")
        .session(&ada)
        .send()
        .await;
    let r = e
        .api(Method::DELETE, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    // Gone, the domain can no longer be published on.
    let mut spec = web("again");
    spec["expose"] = json!({"public": true});
    let r = e
        .api(Method::POST, "/api/v1/services")
        .session(&ada)
        .json(spec)
        .send()
        .await;
    assert_eq!(r.code(), "not_configured", "{}", r.text());
}

#[tokio::test]
async fn a_domain_with_a_token_runs_its_connector() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain")
        .session(&ada)
        .json(json!({"name": "tunnel", "domain": "apps.example.org", "tunnel_token": "eyJ-outside-token"}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert!(!r.text().contains("eyJ-outside-token"));
    let v = r.json();
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["connector"], true);
    assert_eq!(v["status"], "pending", "{v}");
    let pods = e.connectors().await;
    assert_eq!(pods.len(), 1);
    let plan = e.cluster.plan_of("quark", &pods[0].name).unwrap();
    assert_eq!(
        e.cluster
            .secret_data("quark", &plan.secrets[0].secret)
            .unwrap()["token"],
        b"eyJ-outside-token".to_vec()
    );

    e.run_connectors("10.9.8.7").await;
    let v = e
        .api(Method::GET, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["status"], "ready", "{v}");

    // A connector that cannot start says why.
    e.cluster.fail_pull("quark", &pods[0].name).unwrap();
    quark_server::exposure::connector::sync(&e.state)
        .await
        .unwrap();
    let v = e
        .api(Method::GET, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["status"], "error", "{v}");
    assert!(
        v["message"].as_str().unwrap().contains("ImagePullBackOff"),
        "{v}"
    );

    let r = e
        .api(Method::DELETE, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert!(e.connectors().await.is_empty());
    assert!(
        e.cluster
            .secret_data("quark", &plan.secrets[0].secret)
            .is_none()
    );
}

#[tokio::test]
async fn domains_may_not_overlap() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    declare(&e, &ada, "apps", "apps.example.org", "platform").await;
    for (domain, says) in [
        ("apps.example.org", "already"),
        ("example.org", "contains"),
        ("team.apps.example.org", "falls under"),
    ] {
        let r = e
            .api(Method::POST, "/api/v1/integrations/domain")
            .session(&ada)
            .json(json!({"name": "other", "domain": domain}))
            .send()
            .await;
        assert_eq!(r.status, 422, "{domain}: {}", r.text());
        let v = r.violations();
        assert!(
            v.iter()
                .any(|(f, c, m)| f == "domain" && c == "domain_overlaps" && m.contains(says)),
            "{domain}: {v:?}"
        );
    }
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain")
        .session(&ada)
        .json(json!({"name": "other", "domain": "not a domain"}))
        .send()
        .await;
    assert_eq!(r.status, 422);
    // A neighbour is fine.
    declare(&e, &ada, "web", "web.example.org", "platform").await;
}

#[tokio::test]
async fn the_probe_tells_ours_from_something_else_from_unknown() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let d = declare(&e, &ada, "outside", "apps.example.org", "platform").await;
    let id = d["id"].as_str().unwrap().to_string();
    let check = || async {
        let r = e
            .api(Method::POST, &format!("/api/v1/integrations/{id}/check"))
            .session(&ada)
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()
    };

    // Another server answers the domain.
    let other = impostor(200, "hello from somewhere else").await;
    e.outside(|o| o.probe.port = Some(other.port()));
    let v = check().await;
    assert_eq!(v["status"], "error", "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("Something other than this Quark"),
        "{v}"
    );

    // The edge answers with an error.
    let edge = impostor(502, "bad gateway").await;
    e.outside(|o| o.probe.port = Some(edge.port()));
    let v = check().await;
    assert_eq!(v["status"], "error", "{v}");
    assert!(v["message"].as_str().unwrap().contains("502"), "{v}");

    // A redirect is not followed and does not count.
    let moved = impostor(302, "").await;
    e.outside(|o| o.probe.port = Some(moved.port()));
    assert_eq!(check().await["status"], "error");

    // Nothing answers at all: nothing is known, so it stays usable and says so.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    e.outside(|o| o.probe.port = Some(closed));
    let v = check().await;
    assert_eq!(v["status"], "ready", "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("could not be reached"),
        "{v}"
    );

    // This Quark answers again.
    let public = e.public.port();
    e.outside(|o| o.probe.port = Some(public));
    let v = check().await;
    assert_eq!(v["status"], "ready", "{v}");
    assert!(v.get("message").is_none(), "{v}");
}

#[tokio::test]
async fn the_probe_never_asks_an_internal_address() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let d = declare(&e, &ada, "outside", "apps.example.org", "platform").await;
    let id = d["id"].as_str().unwrap().to_string();
    // As in production: the name resolves to a private address, which is refused before any
    // request is made.
    let watched = impostor(200, "should never be asked").await;
    e.outside(|o| {
        o.probe.allow_internal = false;
        o.probe.port = Some(watched.port());
        o.probe.resolve = Some(vec!["10.0.0.5".parse().unwrap()]);
    });
    let v = e
        .api(Method::POST, &format!("/api/v1/integrations/{id}/check"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["status"], "ready", "{v}");
    assert!(
        v["message"].as_str().unwrap().contains("internal address"),
        "{v}"
    );
    e.outside(|o| o.probe.resolve = Some(vec!["127.0.0.1".parse().unwrap()]));
    let v = e
        .api(Method::POST, &format!("/api/v1/integrations/{id}/check"))
        .session(&ada)
        .send()
        .await
        .json();
    assert!(v["message"].as_str().unwrap().contains("127.0.0.1"), "{v}");
}
