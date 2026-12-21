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

/// Runs a job's pods to their end with `code` and lets the controllers see it.
async fn finish_job(e: &Edge, owner: &str, id: &str, code: i32) {
    use quark_kube::Cluster;
    e.settle().await;
    e.run_pods(owner, id).await;
    e.settle().await;
    for p in e.cluster.list_pods(Some(id)).await.unwrap() {
        e.cluster
            .finish(&format!("quark-{owner}"), &p.name, code)
            .unwrap();
    }
    e.settle().await;
}

/// The page of the control `panel`, opened with its password.
async fn open_panel(e: &Edge) -> String {
    let page = e
        .private(Method::GET, PANEL, "/")
        .header("authorization", &basic("open sesame"))
        .html()
        .send()
        .await;
    assert_eq!(page.status, 200, "{}", page.text());
    page.text()
}

/// A press on that page, as its script or an agent sends it.
async fn press_panel(e: &Edge, csrf: &str, target: &str, action: &str) -> Resp {
    e.private(Method::POST, PANEL, "/_quark/action")
        .header("authorization", &basic("open sesame"))
        .header("sec-fetch-site", "same-origin")
        .header("accept", "application/json")
        .form(&format!("csrf={csrf}&target={target}&action={action}"))
        .send()
        .await
}

async fn job_state(e: &Edge, who: &Session, id: &str) -> String {
    let r = e
        .api(Method::GET, &format!("/api/v1/jobs/{id}"))
        .session(who)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()["state"].as_str().unwrap().to_string()
}

async fn control_jobs(e: &Edge, who: &Session, id: &str) -> Value {
    let r = e
        .api(Method::GET, &format!("/api/v1/controls/{id}"))
        .session(who)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()["spec"]["jobs"].clone()
}

/// Start on a job that is over submits it again as a new job. The control looks after that one
/// from then on: the page that started a run shows it and can stop it.
#[tokio::test]
async fn a_control_follows_a_job_that_is_run_again() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    e.secret(&ada, "panel-pass", "open sesame").await;
    let r = e
        .api(Method::POST, "/api/v1/apply")
        .session(&ada)
        .json(json!({
            "pipeline": "nightly",
            "jobs": [
                {"name": "prepare", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"}},
                {"name": "train", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"}, "after": ["prepare"]},
            ],
            "controls": [{
                "name": "panel", "jobs": ["train", "prepare"],
                "expose": {"access": {"mode": "password", "secret": "panel-pass"}},
            }],
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let applied = r.json();
    let id_of = |name: &str| -> String {
        applied["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["spec"]["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (prepare, train) = (id_of("prepare"), id_of("train"));
    let control = applied["controls"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(
        control_jobs(&e, &ada, &control).await,
        json!([train, prepare])
    );
    finish_job(&e, "ada", &prepare, 0).await;
    finish_job(&e, "ada", &train, 0).await;
    assert_eq!(job_state(&e, &ada, &train).await, "succeeded");
    e.refresh().await;

    let page = open_panel(&e).await;
    let csrf = csrf_of(&page);
    assert!(page.contains(&format!("id=\"t-{train}\"")), "{page}");

    let r = press_panel(&e, &csrf, &train, "start").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let answer = r.json();
    assert_eq!(answer["message"], "Starting train.");
    let again = answer["target"].as_str().unwrap().to_string();
    assert_ne!(again, train, "a job that is over runs again as a new job");

    // The control names the new job where the old one stood, and so does its page: the run it
    // started is the one it shows, with a Stop that reaches it.
    assert_eq!(
        control_jobs(&e, &ada, &control).await,
        json!([again, prepare])
    );
    let page = open_panel(&e).await;
    assert!(page.contains(&format!("id=\"t-{again}\"")), "{page}");
    assert!(!page.contains(&format!("id=\"t-{train}\"")), "{page}");
    assert!(page.contains("Job · Waiting to start"), "{page}");
    let r = press_panel(&e, &csrf, &again, "stop").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["target"], again);
    e.settle().await;
    assert_eq!(job_state(&e, &ada, &again).await, "cancelled");
    // The job that was over is not the page's any more, and is still the pipeline's history.
    let r = press_panel(&e, &csrf, &train, "start").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert_eq!(job_state(&e, &ada, &train).await, "succeeded");

    // Pressing Start again does not pile up runs the page cannot see: each is the one it shows.
    let r = press_panel(&e, &csrf, &again, "start").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let third = r.json()["target"].as_str().unwrap().to_string();
    assert_ne!(third, again);
    assert_eq!(
        control_jobs(&e, &ada, &control).await,
        json!([third, prepare])
    );

    // A retry from anywhere else moves the control too, in a pipeline and outside one.
    let r = e
        .api(Method::POST, &format!("/api/v1/jobs/{prepare}/retry"))
        .session(&ada)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    let prepared = r.json()["id"].as_str().unwrap().to_string();
    assert_eq!(
        control_jobs(&e, &ada, &control).await,
        json!([third, prepared])
    );

    let r = e
        .api(Method::POST, "/api/v1/jobs")
        .session(&ada)
        .json(json!({"name": "loose", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"}}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let loose = r.json()["id"].as_str().unwrap().to_string();
    let r = e
        .api(Method::POST, "/api/v1/controls")
        .session(&ada)
        .json(json!({
            "name": "hand", "jobs": ["loose"],
            "expose": {"access": {"mode": "quark"}},
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let hand = r.json()["id"].as_str().unwrap().to_string();
    assert_eq!(control_jobs(&e, &ada, &hand).await, json!([loose]));
    finish_job(&e, "ada", &loose, 1).await;
    assert_eq!(job_state(&e, &ada, &loose).await, "failed");
    let r = e
        .api(Method::POST, &format!("/api/v1/jobs/{loose}/retry"))
        .session(&ada)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    let retried = r.json()["id"].as_str().unwrap().to_string();
    assert_eq!(control_jobs(&e, &ada, &hand).await, json!([retried]));
    // The pipeline's control is not about that job.
    assert_eq!(
        control_jobs(&e, &ada, &control).await,
        json!([third, prepared])
    );
}

/// Stop and start from the page: the stage that waited for the stopped one failed with it, and
/// Start brings both back, so the pipeline goes on as it would have.
#[tokio::test]
async fn starting_a_stopped_stage_from_the_page_brings_back_what_waited() {
    let e = Edge::start().await;
    let ada = e.setup().await;
    e.secret(&ada, "panel-pass", "open sesame").await;
    let job = |name: &str, after: Value| {
        json!({"name": name, "image": "registry.example.com/x:1",
               "resources": {"cpu": "1", "memory": "1Gi"}, "after": after})
    };
    let r = e
        .api(Method::POST, "/api/v1/apply")
        .session(&ada)
        .json(json!({
            "pipeline": "nightly",
            "jobs": [job("train", json!([])), job("evaluate", json!(["train"]))],
            "controls": [{
                "name": "panel", "jobs": ["train", "evaluate"],
                "expose": {"access": {"mode": "password", "secret": "panel-pass"}},
            }],
        }))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let applied = r.json();
    let train = applied["jobs"][0]["id"].as_str().unwrap().to_string();
    let evaluate = applied["jobs"][1]["id"].as_str().unwrap().to_string();
    let control = applied["controls"][0]["id"].as_str().unwrap().to_string();
    e.settle().await;
    e.run_pods("ada", &train).await;
    e.settle().await;
    assert_eq!(job_state(&e, &ada, &train).await, "running");
    e.refresh().await;

    let page = open_panel(&e).await;
    let csrf = csrf_of(&page);
    let r = press_panel(&e, &csrf, &train, "stop").await;
    assert_eq!(r.status, 200, "{}", r.text());
    e.settle().await;
    e.settle().await;
    assert_eq!(job_state(&e, &ada, &train).await, "cancelled");
    assert_eq!(job_state(&e, &ada, &evaluate).await, "failed");
    let page = open_panel(&e).await;
    assert!(page.contains("Job · Stopped"), "{page}");

    let r = press_panel(&e, &csrf, &train, "start").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let train2 = r.json()["target"].as_str().unwrap().to_string();
    let now = control_jobs(&e, &ada, &control).await;
    let evaluate2 = now[1].as_str().unwrap().to_string();
    assert_eq!(now[0], train2, "{now}");
    assert!(train2 != train && evaluate2 != evaluate, "{now}");
    // Both rows are the new jobs, and the second waits for the first.
    let page = open_panel(&e).await;
    for id in [&train2, &evaluate2] {
        assert!(page.contains(&format!("id=\"t-{id}\"")), "{page}");
    }
    for id in [&train, &evaluate] {
        assert!(!page.contains(&format!("id=\"t-{id}\"")), "{page}");
    }
    let r = e
        .api(Method::GET, &format!("/api/v1/jobs/{evaluate2}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.json()["spec"]["after"], json!([train2]), "{}", r.text());

    finish_job(&e, "ada", &train2, 0).await;
    finish_job(&e, "ada", &evaluate2, 0).await;
    let r = e
        .api(Method::GET, "/api/v1/pipelines/nightly")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.json()["state"], "succeeded", "{}", r.text());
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
