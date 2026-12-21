//! Cloudflare integrations against the mock of Cloudflare's API: what a token is missing, the
//! whole setup with its connector and publishing, an adopted tunnel, a rate limit, a failure
//! half-way, the connector's lifecycle on the fake cluster, and teardown.

use quark_cloudflare::mock::{ACCOUNT, Mock, TOKEN, TUNNEL};

use super::*;

async fn with_mock() -> (Edge, Mock, Session) {
    let e = Edge::start().await;
    let mock = Mock::start().await;
    let base = mock.base_url();
    e.outside(|o| o.cloudflare_api = base);
    let ada = e.setup().await;
    (e, mock, ada)
}

fn setup(name: &str) -> Value {
    json!({"name": name, "account_id": ACCOUNT, "zone": "example.com", "api_token": TOKEN})
}

async fn connect(e: &Edge, ada: &Session, body: Value, scope: &str) -> Resp {
    e.api(
        Method::POST,
        &format!("/api/v1/integrations/cloudflare?scope={scope}"),
    )
    .session(ada)
    .json(body)
    .send()
    .await
}

async fn integration(e: &Edge, s: &Session, id: &str) -> Value {
    let r = e
        .api(Method::GET, &format!("/api/v1/integrations/{id}"))
        .session(s)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

#[tokio::test]
async fn each_missing_permission_is_named_with_where_to_add_it() {
    let (e, mock, ada) = with_mock().await;
    for (forbidden, permission) in [
        ("/cfd_tunnel", "Cloudflare Tunnel"),
        ("/zones", "Zone"),
        ("/dns_records", "DNS"),
    ] {
        mock.with(|s| s.forbidden = vec![forbidden.into()]);
        let r = connect(&e, &ada, setup("edge"), "platform").await;
        assert_eq!(r.status, 422, "{forbidden}: {}", r.text());
        let v = r.violations();
        assert!(
            v.iter().any(|(f, c, m)| f == "api_token"
                && c == "missing_permission"
                && m.contains(permission)
                && m.contains("API Tokens")),
            "{forbidden}: {v:?}"
        );
    }
    mock.with(|s| s.forbidden.clear());

    let mut wrong = setup("edge");
    wrong["api_token"] = json!("not-the-token");
    let r = connect(&e, &ada, wrong, "platform").await;
    assert_eq!(r.status, 422, "{}", r.text());
    assert!(r.violations().iter().any(|(f, _, _)| f == "api_token"));
    assert!(
        !r.text().contains("not-the-token"),
        "a token is never echoed"
    );

    // Nothing was made or kept for any of these.
    let list = e
        .api(Method::GET, "/api/v1/integrations")
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(list, json!([]));
    assert_eq!(
        mock.with(|s| s.tunnels.len()),
        1,
        "only the tunnel that was there"
    );
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn setting_up_publishes_runs_a_connector_and_tears_down() {
    let (e, mock, ada) = with_mock().await;
    let r = connect(&e, &ada, setup("edge"), "platform").await;
    assert_eq!(r.status, 201, "{}", r.text());
    let created = r.json();
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["kind"], "cloudflare");
    assert_eq!(created["domain"], "example.com");
    assert_eq!(created["connector"], true);
    assert_eq!(created["status"], "pending", "{created}");
    assert!(!r.text().contains(TOKEN), "the API token is never returned");
    assert!(
        !r.text().contains("eyJhIjoi"),
        "the tunnel token is never returned"
    );

    // The tunnel was made, with the wildcard published and the catch-all last.
    let tunnel = mock.with(|s| {
        s.tunnels
            .iter()
            .find(|t| t["name"] == "quark-edge")
            .cloned()
            .unwrap()
    });
    let tunnel_id = tunnel["id"].as_str().unwrap().to_string();
    assert_eq!(created["tunnel_id"], tunnel_id);
    assert!(mock.record_names().contains("*.example.com"));
    let ingress = mock.with(|s| s.configs[&tunnel_id].1["ingress"].clone());
    assert_eq!(ingress[0]["hostname"], "*.example.com");
    assert_eq!(
        ingress[0]["service"],
        e.state
            .config
            .gateway
            .tunnel_target
            .as_str()
            .trim_end_matches('/')
    );
    assert!(
        ingress
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .get("hostname")
            .is_none()
    );

    // One connector in Quark's namespace, its token in a secret and never in its arguments.
    let pods = e.connectors().await;
    assert_eq!(pods.len(), 1);
    let pod = &pods[0];
    assert_eq!(pod.namespace, "quark");
    let plan = e.cluster.plan_of(&pod.namespace, &pod.name).unwrap();
    assert_eq!(plan.image, e.state.config.gateway.cloudflared_image);
    assert_eq!(
        plan.args,
        [
            "tunnel",
            "--no-autoupdate",
            "--metrics",
            "0.0.0.0:2000",
            "--protocol",
            "auto",
            "run"
        ]
    );
    assert_eq!(plan.secrets[0].env, "TUNNEL_TOKEN");
    let data = e
        .cluster
        .secret_data("quark", &plan.secrets[0].secret)
        .expect("the token's secret");
    assert_eq!(data["token"], format!("eyJhIjoi{tunnel_id}").into_bytes());
    assert!(
        plan.args
            .iter()
            .chain(plan.env.values())
            .all(|a| !a.contains("eyJhIjoi")),
        "the token is in no argument and no literal variable"
    );

    // Once the connector runs, the integration is ready and its domain can be published on.
    e.run_connectors("10.1.2.3").await;
    let v = integration(&e, &ada, &id).await;
    assert_eq!(v["status"], "ready", "{v}");
    let up = upstream().await;
    let mut spec = web("demo");
    spec["expose"] = json!({"public": true, "access": {"mode": "open"}});
    let svc = e.running_service(&ada, "ada", spec, up).await;
    let public = svc["urls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["public"] == true)
        .unwrap()["url"]
        .clone();
    assert_eq!(public, "https://demo-ada.example.com");
    assert_eq!(integration(&e, &ada, &id).await["hostnames"], 1);
    let r = e
        .public(Method::GET, "demo-ada.example.com", "/through-the-tunnel")
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["path"], "/through-the-tunnel");
    // The wildcard covers it: no record of its own.
    assert!(!mock.record_names().contains("demo-ada.example.com"));

    // An explicit hostname deeper down gets its own record and rule.
    let mut deep = web("deep");
    deep["expose"] =
        json!({"public": true, "hostname": "a.b.example.com", "access": {"mode": "open"}});
    e.running_service(&ada, "ada", deep, up).await;
    quark_server::exposure::cloudflare::reconcile(&e.state, &id, false)
        .await
        .unwrap();
    assert!(mock.record_names().contains("a.b.example.com"));
    let v = integration(&e, &ada, &id).await;
    assert_eq!(v["hostnames"], 2);
    assert_eq!(
        v["status"], "ready",
        "a certificate warning is not a failure: {v}"
    );
    assert!(
        v["message"].as_str().unwrap_or("").contains("certificate"),
        "{v}"
    );

    // Refused while anything is published through it.
    let r = e
        .api(Method::DELETE, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("2 hostnames"), "{}", r.text());

    for name in ["demo", "deep"] {
        let r = e
            .api(Method::DELETE, &format!("/api/v1/services/{name}"))
            .session(&ada)
            .send()
            .await;
        assert!(r.status < 300, "{}", r.text());
    }
    let r = e
        .api(Method::DELETE, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    // The tunnel Quark made is gone with its records, the connector with its secret.
    assert!(mock.with(|s| {
        s.tunnels
            .iter()
            .any(|t| t["id"] == json!(tunnel_id) && !t["deleted_at"].is_null())
    }));
    assert!(mock.record_names().is_empty(), "{:?}", mock.record_names());
    assert!(e.connectors().await.is_empty());
    assert!(
        e.cluster
            .secret_data("quark", &plan.secrets[0].secret)
            .is_none()
    );
    let audit = e.last_audit("integration.delete").await;
    assert!(
        audit.summary.contains("with its tunnel"),
        "{}",
        audit.summary
    );
    for entry in e.audit_log().await {
        assert!(!entry.summary.contains(TOKEN));
    }
    mock.assert_nothing_refused();
}

#[tokio::test]
async fn a_name_that_cannot_be_published_is_its_own_trouble() {
    let (e, mock, ada) = with_mock().await;
    // The zone's apex already has a record someone else made.
    mock.with(|s| {
        s.records.push(json!({
            "id": "rec-someone-elses", "type": "A", "name": "example.com",
            "content": "192.0.2.10", "proxied": true, "ttl": 1,
        }))
    });
    let r = connect(&e, &ada, setup("edge"), "platform").await;
    assert_eq!(r.status, 201, "{}", r.text());
    let id = r.json()["id"].as_str().unwrap().to_string();
    e.run_connectors("192.0.2.20").await;
    assert_eq!(integration(&e, &ada, &id).await["status"], "ready");
    let up = upstream().await;

    // A member who may publish takes a name one label under the platform's domain, which the
    // wildcard covers. The domain itself and deeper names are not theirs to ask for.
    let grace = e.user(&ada, "grace", "member").await;
    let r = e
        .api(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"overrides": {"public_services": true}}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    for host in ["example.com", "a.b.example.com"] {
        let mut spec = web("site");
        spec["expose"] = json!({"public": true, "hostname": host, "access": {"mode": "open"}});
        let r = e
            .api(Method::POST, "/api/v1/services")
            .session(&grace)
            .json(spec)
            .send()
            .await;
        assert_eq!(r.status, 422, "{host}: {}", r.text());
        assert!(r.text().contains("hostname_for_admins"), "{}", r.text());
    }
    let mut spec = web("site");
    spec["expose"] =
        json!({"public": true, "hostname": "shop.example.com", "access": {"mode": "open"}});
    let svc = e.running_service(&grace, "grace", spec, up).await;
    assert_eq!(svc["urls"][1]["url"], "https://shop.example.com", "{svc}");

    // An admin may ask for the apex. With someone else's record in the way it is not
    // published, and that is all: the record is left alone and the integration stays ready.
    let mut spec = web("apex");
    spec["expose"] = json!({"public": true, "hostname": "example.com", "access": {"mode": "open"}});
    e.running_service(&ada, "ada", spec, up).await;
    quark_server::exposure::cloudflare::reconcile(&e.state, &id, true)
        .await
        .unwrap();
    let v = integration(&e, &ada, &id).await;
    assert_eq!(v["status"], "ready", "{v}");
    let message = v["message"].as_str().unwrap_or_default();
    assert!(message.contains("already has a DNS record"), "{v}");
    assert!(mock.with(|s| s.records.iter().any(|r| r["id"] == "rec-someone-elses")));
    // The service says why its address does not answer.
    let apex = e
        .api(Method::GET, "/api/v1/services/apex")
        .session(&ada)
        .send()
        .await
        .json();
    assert!(
        apex["message"]
            .as_str()
            .unwrap_or_default()
            .contains("already has a DNS record"),
        "{apex}"
    );

    // Everything else goes on: the dashboard's own address, names already published, and
    // new ones.
    e.refresh().await;
    assert!(e.ex.own_site.active());
    let r = e.public(Method::GET, BASE_HOST, "/").send().await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = e
        .public(Method::GET, "shop.example.com", "/still-here")
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let mut spec = web("demo");
    spec["expose"] = json!({"public": true, "access": {"mode": "open"}});
    let svc = e.running_service(&grace, "grace", spec, up).await;
    assert_eq!(svc["urls"][1]["url"], "https://demo-grace.example.com");

    // Once the name is given up, the note goes with it.
    let r = e
        .api(Method::DELETE, "/api/v1/services/apex")
        .session(&ada)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    quark_server::exposure::cloudflare::reconcile(&e.state, &id, true)
        .await
        .unwrap();
    let v = integration(&e, &ada, &id).await;
    assert!(
        !v["message"]
            .as_str()
            .unwrap_or_default()
            .contains("already has a DNS record"),
        "{v}"
    );
}

#[tokio::test]
async fn a_tunnel_that_exists_is_adopted_and_kept() {
    let (e, mock, ada) = with_mock().await;
    // `quark-main` is already in the account.
    let r = connect(&e, &ada, setup("main"), "platform").await;
    assert_eq!(r.status, 201, "{}", r.text());
    let id = r.json()["id"].as_str().unwrap().to_string();
    assert_eq!(r.json()["tunnel_id"], TUNNEL);
    assert_eq!(mock.with(|s| s.tunnels.len()), 1, "no second tunnel");
    assert!(
        e.last_audit("integration.create")
            .await
            .summary
            .contains("adopted")
    );
    // Someone's own rule on the adopted tunnel survives Quark leaving.
    mock.with(|s| {
        let cfg = &mut s.configs.get_mut(TUNNEL).unwrap().1;
        let rules = cfg["ingress"].as_array_mut().unwrap();
        rules.insert(
            0,
            json!({"hostname": "wiki.example.com", "service": "http://wiki:80"}),
        );
    });

    let r = e
        .api(Method::DELETE, &format!("/api/v1/integrations/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert!(mock.with(|s| s.tunnels[0]["deleted_at"].is_null()), "kept");
    assert!(mock.record_names().is_empty());
    assert_eq!(mock.ingress_hosts(), ["wiki.example.com", "*catch-all*"]);
}

#[tokio::test]
async fn a_rate_limit_is_waited_out_without_failing_the_integration() {
    let (e, mock, ada) = with_mock().await;
    // The first ingress update is rate limited for longer than Quark waits in a request.
    mock.fault(
        Method::PUT,
        "/configurations",
        429,
        quark_cloudflare::mock::error_body(10013, "Rate limited"),
        Some("120"),
    );
    let r = connect(&e, &ada, setup("edge"), "platform").await;
    assert_eq!(r.status, 201, "{}", r.text());
    let id = r.json()["id"].as_str().unwrap().to_string();
    assert_ne!(r.json()["status"], "error", "{}", r.text());
    let tunnel_id = r.json()["tunnel_id"].as_str().unwrap().to_string();
    assert!(mock.with(|s| !s.configs.contains_key(&tunnel_id)));

    // Until Cloudflare's wait is over, passes do not call it at all.
    mock.take_requests();
    let changed = quark_server::exposure::cloudflare::reconcile(&e.state, &id, true)
        .await
        .unwrap();
    assert!(!changed);
    assert!(mock.take_requests().is_empty());

    // After it, the next pass finishes the job.
    quark_server::exposure::cloudflare::forget(&e.ex, &id);
    let changed = quark_server::exposure::cloudflare::reconcile(&e.state, &id, true)
        .await
        .unwrap();
    assert!(changed);
    assert!(mock.with(|s| s.configs.contains_key(&tunnel_id)));
}

#[tokio::test]
async fn a_failure_half_way_is_an_error_that_check_finishes() {
    let (e, mock, ada) = with_mock().await;
    // The tunnel can be made, but its connector token cannot be read.
    mock.with(|s| s.forbidden = vec!["/token".into()]);
    let r = connect(&e, &ada, setup("edge"), "platform").await;
    assert_eq!(r.status, 201, "{}", r.text());
    let v = r.json();
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["status"], "error", "{v}");
    let message = v["message"].as_str().unwrap();
    assert!(
        message.contains("quark-edge") && message.contains("check"),
        "{message}"
    );
    assert!(e.connectors().await.is_empty(), "no token, no connector");

    // Fixed in Cloudflare; check reads the token, starts the connector and publishes.
    mock.with(|s| s.forbidden.clear());
    let r = e
        .api(Method::POST, &format!("/api/v1/integrations/{id}/check"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["status"], "pending", "{}", r.text());
    assert_eq!(e.connectors().await.len(), 1);
    e.run_connectors("10.1.2.3").await;
    let r = e
        .api(Method::POST, &format!("/api/v1/integrations/{id}/check"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.json()["status"], "ready", "{}", r.text());
    assert!(mock.record_names().contains("*.example.com"));
    // A tunnel that was made is never made twice.
    assert_eq!(
        mock.with(|s| s
            .tunnels
            .iter()
            .filter(|t| t["name"] == "quark-edge")
            .count()),
        1
    );
}

#[tokio::test]
async fn the_connector_comes_back_and_follows_its_token() {
    let (e, mock, ada) = with_mock().await;
    let r = connect(&e, &ada, setup("edge"), "platform").await;
    let id = r.json()["id"].as_str().unwrap().to_string();
    e.run_connectors("10.1.2.3").await;
    let first = e.connectors().await[0].name.clone();

    // A connector that disappears is put back.
    e.cluster.lose_pod("quark", &first);
    assert!(e.connectors().await.is_empty());
    quark_server::exposure::connector::sync(&e.state)
        .await
        .unwrap();
    let again = e.connectors().await;
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].name, first);

    // A new token in Cloudflare reaches a new connector, and the old one goes.
    mock.with(|s| s.token_version = 1);
    let r = e
        .api(Method::POST, &format!("/api/v1/integrations/{id}/check"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let now = e.connectors().await;
    assert_eq!(now.len(), 1, "{now:?}");
    assert_ne!(now[0].name, first);
    let plan = e.cluster.plan_of("quark", &now[0].name).unwrap();
    let data = e
        .cluster
        .secret_data("quark", &plan.secrets[0].secret)
        .unwrap();
    assert!(String::from_utf8_lossy(&data["token"]).ends_with("-1"));

    // The connector counts as other use of its node, once.
    e.run_connectors("10.1.2.3").await;
    use quark_kube::Cluster;
    let nodes = e.cluster.nodes().await.unwrap();
    assert_eq!(nodes[0].other, quark_model::Resources::new(100, 128, 0));
}

#[tokio::test]
async fn who_may_set_up_which_integration() {
    let (e, _mock, ada) = with_mock().await;
    let grace = e.user(&ada, "grace", "member").await;
    // The platform's needs an admin.
    let r = connect(&e, &grace, setup("edge"), "platform").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(r.text().contains("Only an admin"), "{}", r.text());
    // An admin's token made without the admin scope is told which scope it lacks.
    let token = e.token(&ada, "laptop").await;
    let r = e
        .api(Method::POST, "/api/v1/integrations/domain?scope=platform")
        .bearer(&token)
        .json(json!({"name": "apps", "domain": "apps.example.org"}))
        .send()
        .await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(r.text().contains("admin scope"), "{}", r.text());
    // A member's own needs the own_integrations permission, which members lack by default.
    let r = connect(&e, &grace, setup("edge"), "user").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert_eq!(r.code(), "policy_denied");

    // Everyone sees the platform's; nobody but its owner and admins sees a user's own.
    let platform = declare(&e, &ada, "apps", "apps.example.org", "platform").await;
    let own = declare(&e, &ada, "mine", "ada.example.net", "user").await;
    let seen = e
        .api(Method::GET, "/api/v1/integrations")
        .session(&grace)
        .send()
        .await
        .json();
    let ids: Vec<&str> = seen
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [platform["id"].as_str().unwrap()]);
    let r = e
        .api(
            Method::GET,
            &format!("/api/v1/integrations/{}", own["id"].as_str().unwrap()),
        )
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 404);
    let r = e
        .api(
            Method::DELETE,
            &format!("/api/v1/integrations/{}", platform["id"].as_str().unwrap()),
        )
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 403);
}
