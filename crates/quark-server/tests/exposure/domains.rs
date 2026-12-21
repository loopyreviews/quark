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
    // Ada's own, so its connector and its token live in Ada's namespace, not in Quark's.
    let pods = e.connectors().await;
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].namespace, "quark-ada");
    let plan = e.cluster.plan_of("quark-ada", &pods[0].name).unwrap();
    assert_eq!(
        e.cluster
            .secret_data("quark-ada", &plan.secrets[0].secret)
            .unwrap()["token"],
        b"eyJ-outside-token".to_vec()
    );
    assert!(
        e.cluster
            .secret_data("quark", &plan.secrets[0].secret)
            .is_none()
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
    e.cluster.fail_pull("quark-ada", &pods[0].name).unwrap();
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
            .secret_data("quark-ada", &plan.secrets[0].secret)
            .is_none()
    );
}

#[tokio::test]
async fn the_platform_s_connector_runs_in_quark_s_namespace() {
    // The namespace Quark is installed in was made by its installer and does not carry Quark's
    // mark (the harness says so to the fake cluster). Quark runs the connector there without
    // asking the cluster to make or adopt the namespace, which a real cluster refuses.
    let e = Edge::start().await;
    let ada = e.setup().await;
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain?scope=platform")
        .session(&ada)
        .json(json!({"name": "tunnel", "domain": "apps.example.org", "tunnel_token": "eyJ-platform-token"}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_ne!(r.json()["status"], "error", "{}", r.text());
    let pods = e.connectors().await;
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].namespace, "quark");
    let plan = e.cluster.plan_of("quark", &pods[0].name).unwrap();
    assert_eq!(
        e.cluster
            .secret_data("quark", &plan.secrets[0].secret)
            .unwrap()["token"],
        b"eyJ-platform-token".to_vec()
    );
}

#[tokio::test]
async fn a_disabled_owner_s_connector_is_stopped_and_comes_back() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let r = e
        .api(Method::POST, "/api/v1/users")
        .session(&ada)
        .json(json!({
            "username": "grace", "role": "member", "password": PASSWORD,
            "overrides": {"own_integrations": true},
        }))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = e
        .api(Method::POST, "/api/v1/auth/login")
        .json(json!({"login": "grace", "password": PASSWORD}))
        .send()
        .await;
    let grace = r.session();
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain")
        .session(&grace)
        .json(json!({"name": "tunnel", "domain": "grace.example.net", "tunnel_token": "eyJ-grace-token"}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let id = r.json()["id"].as_str().unwrap().to_string();
    let pods = e.connectors().await;
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].namespace, "quark-grace");
    let secret = quark_server::exposure::connector::secret_name(&id);
    assert!(e.cluster.secret_data("quark-grace", &secret).is_some());
    e.run_connectors("10.9.8.7").await;

    let set_status = |status: &'static str| {
        let (e, ada) = (&e, &ada);
        async move {
            let r = e
                .api(Method::PATCH, "/api/v1/users/grace")
                .session(ada)
                .json(json!({"status": status}))
                .send()
                .await;
            assert_eq!(r.status, 200, "{}", r.text());
            quark_server::exposure::connector::sync(&e.state)
                .await
                .unwrap();
        }
    };
    // Disabled: the tunnel into the cluster is theirs, so it stops, and its token goes too.
    set_status("disabled").await;
    assert!(e.connectors().await.is_empty());
    assert!(e.cluster.secret_data("quark-grace", &secret).is_none());
    let v = e
        .api(Method::GET, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["status"], "error", "{v}");
    assert!(v["message"].as_str().unwrap().contains("disabled"), "{v}");

    // Enabled again, it comes back on its own.
    set_status("active").await;
    let pods = e.connectors().await;
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].namespace, "quark-grace");
    assert!(e.cluster.secret_data("quark-grace", &secret).is_some());
    e.run_connectors("10.9.8.7").await;
    let v = e
        .api(Method::GET, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(v["status"], "ready", "{v}");
}

#[tokio::test]
async fn an_account_has_room_for_a_few_of_its_own() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    for i in 0..quark_server::exposure::integrations::MAX_OWN_INTEGRATIONS {
        declare(
            &e,
            &ada,
            &format!("own{i}"),
            &format!("own{i}.example.org"),
            "user",
        )
        .await;
    }
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain")
        .session(&ada)
        .json(json!({"name": "one-more", "domain": "more.example.org"}))
        .send()
        .await;
    assert_eq!(r.status, 429, "{}", r.text());
    assert_eq!(r.code(), "quota_exceeded", "{}", r.text());
    // The platform's are not counted, and deleting one makes room.
    declare(&e, &ada, "shared", "shared.example.org", "platform").await;
    let mine = e
        .api(Method::GET, "/api/v1/integrations")
        .session(&ada)
        .send()
        .await
        .json();
    let first = mine
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "own0")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = e
        .api(Method::DELETE, &format!("/api/v1/integrations/{first}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    declare(&e, &ada, "one-more", "more.example.org", "user").await;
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
async fn a_probe_that_came_too_early_is_asked_again_on_its_own() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    // Until the tunnel is connected the edge answers for the domain with an error of its own.
    let edge = impostor(530, "error code: 1033").await;
    e.outside(|o| o.probe.port = Some(edge.port()));
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain?scope=platform")
        .session(&ada)
        .json(json!({"name": "tunnel", "domain": "apps.example.org", "tunnel_token": "eyJ-early"}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let v = r.json();
    let id = v["id"].as_str().unwrap().to_string();
    // The connector is still starting, so what the probe met is no verdict yet.
    assert_eq!(v["status"], "pending", "{v}");

    // The connector comes up and the domain leads here. Nobody runs check.
    let public = e.public.port();
    e.outside(|o| o.probe.port = Some(public));
    e.run_connectors("10.9.8.7").await;
    let (e, ada, id) = (&e, &ada, &id);
    e.eventually("the integration becoming ready on its own", || async move {
        let v = e
            .api(Method::GET, &format!("/api/v1/integrations/{id}"))
            .session(ada)
            .send()
            .await
            .json();
        v["status"] == "ready" && v.get("message").is_none()
    })
    .await;
}

#[tokio::test]
async fn the_probe_does_not_read_an_answer_without_end() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let d = declare(&e, &ada, "outside", "apps.example.org", "platform").await;
    let id = d["id"].as_str().unwrap().to_string();
    // Something answers the domain with 200 and a body that never ends. It gives way between
    // pieces without a timer: a machine that delays short timers (a laptop saving power) would
    // otherwise stretch the few pieces the probe reads past the time this test allows.
    let app = Router::new().fallback(|| async {
        let s = async_stream::stream! {
            loop {
                yield Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; 1024]));
                tokio::task::yield_now().await;
            }
        };
        axum::body::Body::from_stream(s)
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    e.outside(|o| {
        o.probe.port = Some(port);
        o.probe.timeout = Duration::from_secs(30);
    });
    let started = std::time::Instant::now();
    let v = e
        .api(Method::POST, &format!("/api/v1/integrations/{id}/check"))
        .session(&ada)
        .send()
        .await
        .json();
    // It stopped reading long before the timeout, and what answered is not this Quark.
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(v["status"], "error", "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("Something other than this Quark"),
        "{v}"
    );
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
