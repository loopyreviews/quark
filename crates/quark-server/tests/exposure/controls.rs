//! Controls: created with checked targets, served by the gateway, buttons that act as the
//! owner through the control, refusals, expiry and controls in a manifest.

use super::*;

const PANEL: &str = "panel-ada.gw.example.com";

fn basic(p: &str) -> String {
    use base64::Engine as _;
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x:{p}"))
    )
}

fn csrf_of(page: &str) -> String {
    let marker = "name=\"csrf\" value=\"";
    let start = page.find(marker).expect("a csrf field") + marker.len();
    page[start..].split('"').next().unwrap().to_string()
}

/// ada with a running service `demo` and the secret `panel-pass`.
async fn with_demo(e: &Edge) -> (Session, String) {
    let ada = e.setup().await;
    e.secret(&ada, "panel-pass", "open sesame").await;
    let up = upstream().await;
    let svc = e.running_service(&ada, "ada", web("demo"), up).await;
    (ada, svc["id"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn a_button_acts_as_the_owner_through_the_control() {
    let e = Edge::start().await;
    let (ada, demo) = with_demo(&e).await;
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({
            "name": "panel", "title": "Demo panel", "services": ["demo"],
            "expose": {"access": {"mode": "password", "secret": "panel-pass"}},
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let control = r.json();
    // Names become ids when the control is made.
    assert_eq!(control["spec"]["services"], json!([demo]));
    assert_eq!(
        control["urls"][0]["url"],
        "http://panel-ada.gw.example.com:8081"
    );

    let page = e
        .private(Method::GET, PANEL, "/")
        .header("authorization", &basic("open sesame"))
        .html()
        .send()
        .await;
    assert_eq!(page.status, 200, "{}", page.text());
    let text = page.text();
    assert!(
        text.contains("Demo panel") && text.contains("demo"),
        "{text}"
    );
    assert!(text.contains("1 of 1 replicas ready"), "{text}");
    let csrf = csrf_of(&text);

    let r = e
        .private(Method::POST, PANEL, "/_quark/action")
        .header("authorization", &basic("open sesame"))
        .header("sec-fetch-site", "same-origin")
        .header("accept", "application/json")
        .form(&format!("csrf={csrf}&target={demo}&action=stop"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("Stopping demo."), "{}", r.text());

    // The service really stopped, and the audit log says who did it and through what.
    e.settle().await;
    let svc = e
        .api(Method::GET, &format!("/api/v1/services/{demo}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_ne!(svc["state"], "running", "{svc}");
    let entry = e.last_audit("service.stop").await;
    assert_eq!(entry.actor, "ada");
    assert_eq!(entry.token.as_deref(), Some("control panel"), "{entry:?}");
    assert!(
        entry.agent.as_deref().unwrap_or("").contains("password"),
        "{entry:?}"
    );

    // The logs button answers too.
    let r = e
        .private(Method::GET, PANEL, &format!("/_quark/logs?target={demo}"))
        .header("authorization", &basic("open sesame"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
}

#[tokio::test]
async fn actions_not_granted_are_refused() {
    let e = Edge::start().await;
    let (ada, demo) = with_demo(&e).await;
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({
            "name": "panel", "services": [demo.clone()], "actions": ["restart"],
            "expose": {"access": {"mode": "quark"}},
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let token = e.token(&ada, "laptop").await;
    let r = e
        .private(Method::POST, PANEL, "/_quark/action")
        .bearer(&token)
        .header("accept", "application/json")
        .form(&format!("target={demo}&action=stop"))
        .send()
        .await;
    assert_eq!(r.status, 403, "{}", r.text());
    let svc = e
        .api(Method::GET, &format!("/api/v1/services/{demo}"))
        .session(&ada)
        .send()
        .await
        .json();
    assert_eq!(svc["state"], "running");
    // What was granted works, as the owner.
    let r = e
        .private(Method::POST, PANEL, "/_quark/action")
        .bearer(&token)
        .header("accept", "application/json")
        .form(&format!("target={demo}&action=restart"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(e.last_audit("service.restart").await.actor, "ada");
}

#[tokio::test]
async fn an_admin_control_acts_on_another_users_service() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let grace = e.user(&ada, "grace", "member").await;
    let up = upstream().await;
    let svc = e.running_service(&grace, "grace", web("site"), up).await;
    let site = svc["id"].as_str().unwrap().to_string();
    // ada is an admin, so she may name grace's service by id.
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({
            "name": "panel", "services": [site.clone()],
            "expose": {"access": {"mode": "quark"}},
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let token = e.token(&ada, "laptop").await;
    let r = e
        .private(Method::POST, PANEL, "/_quark/action")
        .bearer(&token)
        .header("accept", "application/json")
        .form(&format!("target={site}&action=stop"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("Stopping site."), "{}", r.text());
    assert_eq!(e.last_audit("service.stop").await.actor, "ada");

    // Once she is no longer an admin, the control no longer reaches grace's service.
    let linus = e.user(&ada, "linus", "admin").await;
    let r = e
        .api(Method::PATCH, "/api/v1/users/ada")
        .session(&linus)
        .json(json!({"role": "member"}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    e.settle().await;
    let r = e
        .private(Method::POST, PANEL, "/_quark/action")
        .bearer(&token)
        .header("accept", "application/json")
        .form(&format!("target={site}&action=start"))
        .send()
        .await;
    assert_ne!(r.status, 200, "{}", r.text());
    assert!(r.text().contains("no longer belongs"), "{}", r.text());
}

#[tokio::test]
async fn a_control_shared_with_nobody_opens_for_its_owner_and_admins_only() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    let grace = e.user(&ada, "grace", "member").await;
    let linus = e.user(&ada, "linus", "member").await;
    let up = upstream().await;
    let svc = e.running_service(&grace, "grace", web("train"), up).await;
    let train = svc["id"].as_str().unwrap().to_string();
    // No `expose` at all: signed-in access with nobody listed, the default.
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&grace)
        .json(json!({"name": "panel", "services": ["train"]}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    e.refresh().await;
    let panel = "panel-grace.gw.example.com";
    let theirs = e.token(&linus, "laptop").await;

    // Another member gets no button, no log, no page, and not the service itself either.
    let press = e
        .private(Method::POST, panel, "/_quark/action")
        .bearer(&theirs)
        .header("accept", "application/json")
        .form(&format!("target={train}&action=stop"))
        .send()
        .await;
    assert_eq!(press.status, 403, "{}", press.text());
    for (host, path) in [
        (panel, format!("/_quark/logs?target={train}")),
        (panel, "/".to_string()),
        ("train-grace.gw.example.com", "/".to_string()),
    ] {
        let r = e
            .private(Method::GET, host, &path)
            .bearer(&theirs)
            .header("accept", "application/json")
            .send()
            .await;
        assert_eq!(r.status, 403, "{host}{path}: {}", r.text());
        assert!(r.text().contains("not shared with linus"), "{}", r.text());
    }
    e.settle().await;
    let state = |s: &Session| {
        let (e, s, train) = (&e, s.clone(), train.clone());
        async move {
            e.api(Method::GET, &format!("/api/v1/services/{train}"))
                .session(&s)
                .send()
                .await
                .json()["state"]
                .clone()
        }
    };
    assert_eq!(state(&grace).await, "running");

    // An admin may, and so may its owner.
    let admin = e.token(&ada, "laptop").await;
    let page = e
        .private(Method::GET, panel, "/")
        .bearer(&admin)
        .html()
        .send()
        .await;
    assert_eq!(page.status, 200, "{}", page.text());
    let own = e.token(&grace, "laptop").await;
    let press = e
        .private(Method::POST, panel, "/_quark/action")
        .bearer(&own)
        .header("accept", "application/json")
        .form(&format!("target={train}&action=stop"))
        .send()
        .await;
    assert_eq!(press.status, 200, "{}", press.text());

    // Named on the list, the other member gets in.
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&grace)
        .json(json!({
            "name": "shared", "services": ["train"],
            "expose": {"access": {"mode": "quark", "users": ["linus"]}},
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    e.refresh().await;
    let page = e
        .private(Method::GET, "shared-grace.gw.example.com", "/")
        .bearer(&theirs)
        .html()
        .send()
        .await;
    assert_eq!(page.status, 200, "{}", page.text());
}

#[tokio::test]
async fn controls_are_checked_when_made() {
    let e = Edge::start().await;
    let (ada, _demo) = with_demo(&e).await;
    let grace = e.user(&ada, "grace", "member").await;
    let up = upstream().await;
    let theirs = e.running_service(&grace, "grace", web("mine"), up).await;

    let refused = |spec: Value| {
        let e = &e;
        let ada = ada.clone();
        async move {
            let r = e
                .api(Method::POST, "/api/v1/controls")
                .session(&ada)
                .json(spec)
                .send()
                .await;
            assert_eq!(r.status, 422, "{}", r.text());
            r.violations()
        }
    };
    let v =
        refused(json!({"name": "p", "services": ["demo"], "expose": {"access": {"mode": "open"}}}))
            .await;
    assert!(
        v.iter()
            .any(|(f, c, _)| f == "expose.access" && c == "open_control"),
        "{v:?}"
    );
    let v = refused(json!({"name": "p", "services": ["nothing"]})).await;
    assert!(
        v.iter()
            .any(|(f, c, _)| f == "services[0]" && c == "target_not_found"),
        "{v:?}"
    );
    let v = refused(json!({"name": "p", "services": ["demo"], "expose": {"access": {"mode": "password", "secret": "missing"}}})).await;
    assert!(v.iter().any(|(_, c, _)| c == "secret_not_found"), "{v:?}");

    // grace may not point a control at ada's service, by name or by id.
    let demo_id = e
        .api(Method::GET, "/api/v1/services/demo")
        .session(&ada)
        .send()
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&grace)
        .json(json!({"name": "p", "services": [demo_id]}))
        .send()
        .await;
    assert_eq!(r.status, 422, "{}", r.text());
    // An admin may act on anyone's, so ada's control over grace's service is allowed.
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({"name": "p", "services": [theirs["id"].clone()]}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    // Names are unique per owner.
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({"name": "p", "services": ["demo"]}))
        .send()
        .await;
    assert_eq!(r.status, 422, "{}", r.text());
    // Quark's own address is not for controls.
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({"name": "q", "services": ["demo"], "expose": {"public": true, "hostname": BASE_HOST}}))
        .send()
        .await;
    assert!(r.status >= 400, "{}", r.text());
}

#[tokio::test]
async fn a_control_with_a_ttl_goes_away() {
    let e = Edge::start().await;
    let (ada, _demo) = with_demo(&e).await;
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({"name": "panel", "services": ["demo"], "ttl": "1h"}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert!(r.json()["expires_at"].is_string());
    let token = e.token(&ada, "laptop").await;
    let r = e
        .private(Method::GET, PANEL, "/")
        .bearer(&token)
        .send()
        .await;
    assert_eq!(r.status, 200);

    e.clock.advance(chrono::Duration::seconds(3601));
    let n = quark_server::exposure::controls::expire(&e.state)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let r = e
        .private(Method::GET, PANEL, "/")
        .bearer(&token)
        .send()
        .await;
    assert_eq!(r.status, 404);
    let r = e
        .api(Method::GET, "/api/v1/controls/panel")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 404);
    assert_eq!(e.last_audit("control.expire").await.actor, "system");
}

#[tokio::test]
async fn a_manifest_carries_a_control() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    // A job, so that applying again replaces only what this test is about.
    let manifest = json!({
        "pipeline": "nightly",
        "jobs": [{"name": "train", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"}}],
        "controls": [{"name": "nightly-panel", "jobs": ["train"], "expose": {"access": {"mode": "quark"}}}],
    });
    let r = e
        .api(Method::POST, "/api/v1/apply")
        .session(&ada)
        .json(manifest.clone())
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let applied = r.json();
    let control = &applied["controls"][0];
    let train = applied["jobs"][0]["id"].as_str().unwrap();
    assert_eq!(control["spec"]["jobs"], json!([train]));
    let control_id = control["id"].as_str().unwrap().to_string();

    let p = e
        .api(Method::GET, "/api/v1/pipelines/nightly")
        .session(&ada)
        .send()
        .await;
    assert_eq!(p.status, 200, "{}", p.text());
    assert_eq!(p.json()["controls"][0]["id"], control_id);
    e.refresh().await;
    let token = e.token(&ada, "laptop").await;
    let r = e
        .private(Method::GET, "nightly-panel-ada.gw.example.com", "/")
        .bearer(&token)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());

    // Applied again, it keeps its id and its hostname.
    let r = e
        .api(Method::POST, "/api/v1/apply?replace=true")
        .session(&ada)
        .json(manifest.clone())
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json()["controls"][0]["id"], control_id);

    // A control that names something not in the manifest or the account is refused with
    // its path.
    let r = e
        .api(Method::POST, "/api/v1/apply")
        .session(&ada)
        .json(json!({
            "pipeline": "other",
            "jobs": [{"name": "x", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"}}],
            "controls": [{"name": "bad", "jobs": ["nothing"], "expose": {"access": {"mode": "open"}}}],
        }))
        .send()
        .await;
    assert_eq!(r.status, 422, "{}", r.text());
    let v = r.violations();
    assert!(
        v.iter().any(|(f, _, _)| f == "controls[0].jobs[0]"),
        "{v:?}"
    );
    assert!(
        v.iter().any(|(f, _, _)| f == "controls[0].expose.access"),
        "{v:?}"
    );

    // Deleting the pipeline removes its control.
    let r = e
        .api(Method::DELETE, "/api/v1/pipelines/nightly")
        .session(&ada)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    let r = e
        .api(Method::GET, &format!("/api/v1/controls/{control_id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn a_pipeline_of_only_a_control_is_listed_and_removed() {
    let e = Edge::start().await;
    let (ada, demo) = with_demo(&e).await;
    let r = e
        .api(Method::POST, "/api/v1/apply")
        .session(&ada)
        .json(json!({
            "pipeline": "panels",
            "controls": [{"name": "panel", "services": ["demo"], "expose": {"access": {"mode": "quark"}}}],
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(r.json()["controls"][0]["spec"]["services"], json!([demo]));

    let r = e
        .api(Method::GET, "/api/v1/pipelines")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let names: Vec<String> = r.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["panels"]);

    let r = e
        .api(Method::DELETE, "/api/v1/pipelines/panels")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    let r = e
        .api(Method::GET, "/api/v1/controls/panel")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 404, "{}", r.text());
    // The service it controlled is not part of the pipeline and stays.
    let r = e
        .api(Method::GET, &format!("/api/v1/services/{demo}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.json()["state"], "running", "{}", r.text());
    let r = e
        .api(Method::DELETE, "/api/v1/pipelines/panels")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 404, "{}", r.text());
}
