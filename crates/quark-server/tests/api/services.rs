//! The Services routes: create and its errors, who may see a service, patches and their dry runs,
//! stop, start, restart, delete, logs and events.

use super::*;

fn web(name: &str) -> Value {
    json!({
        "name": name, "image": "registry.example.com/team/web:1", "port": 8080,
        "resources": {"cpu": "1", "memory": "1Gi"},
    })
}

async fn create(s: &Server, who: &Session, spec: Value) -> Value {
    let r = s
        .post("/api/v1/services")
        .session(who)
        .json(spec)
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()
}

#[tokio::test]
async fn a_service_is_created_and_only_its_owner_sees_it() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let linus = s.user(&ada, "linus", "member").await;
    let svc = create(&s, &grace, web("web")).await;
    let id = svc["id"].as_str().unwrap();
    assert_eq!(svc["state"], "deploying");

    let r = s.get("/api/v1/services/web").session(&grace).send().await;
    assert_eq!((r.status, r.json()["id"].as_str()), (200, Some(id)));
    let r = s
        .get(&format!("/api/v1/services/{id}"))
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.code(), "not_found");
    let r = s
        .get(&format!("/api/v1/services/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200);
    let r = s.get("/api/v1/services").session(&linus).send().await;
    assert!(r.json()["items"].as_array().unwrap().is_empty());
    let r = s
        .get("/api/v1/services?all=true")
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.code(), "forbidden");
    let r = s
        .get("/api/v1/services?all=true")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.json()["items"].as_array().unwrap().len(), 1);

    // A second live service of the same name is a conflict.
    let r = s
        .post("/api/v1/services")
        .session(&grace)
        .json(web("web"))
        .send()
        .await;
    assert_eq!(r.code(), "conflict");
    // Publishing needs the permission, and an integration this platform does not have.
    let mut public = web("site");
    public["expose"] = json!({"public": true});
    let r = s
        .post("/api/v1/services")
        .session(&grace)
        .json(public.clone())
        .send()
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "policy_denied"),
        "{}",
        r.text()
    );
    let r = s
        .post("/api/v1/services")
        .session(&ada)
        .json(public)
        .send()
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (501, "not_configured"),
        "{}",
        r.text()
    );

    s.settle().await;
    s.run_pods("grace", id).await;
    s.settle().await;
    let r = s
        .get(&format!("/api/v1/services/{id}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["state"], "running", "{}", r.text());
    assert_eq!(r.json()["ready_replicas"], 1);
}

#[tokio::test]
async fn a_patch_is_estimated_against_what_the_service_holds() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let mut spec = web("web");
    spec["replicas"] = json!(2);
    create(&s, &grace, spec).await;
    s.settle().await;

    let r = s
        .req(Method::PATCH, "/api/v1/services/web?dry_run=true")
        .session(&grace)
        .json(json!({"replicas": 3}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["fits_now"], true, "{}", r.text());
    // Four cores of eight are held by its own replicas; six replicas need six, so it fits; nine
    // would not.
    let r = s
        .req(Method::PATCH, "/api/v1/services/web?dry_run=true")
        .session(&grace)
        .json(json!({"replicas": 6}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = s.get("/api/v1/services/web").session(&grace).send().await;
    assert_eq!(r.json()["spec"]["replicas"], 2, "a dry run changes nothing");

    let r = s
        .req(Method::PATCH, "/api/v1/services/web")
        .session(&grace)
        .json(json!({"replicas": 3, "env": {"MODE": "fast"}}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["spec"]["replicas"], 3);
    let r = s
        .req(Method::PATCH, "/api/v1/services/web")
        .session(&grace)
        .json(json!({"replicas": 0}))
        .send()
        .await;
    assert_eq!(r.code(), "validation_failed", "{}", r.text());
}

#[tokio::test]
async fn stop_start_restart_and_delete() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let linus = s.user(&ada, "linus", "member").await;
    let svc = create(&s, &grace, web("web")).await;
    let id = svc["id"].as_str().unwrap().to_string();
    s.settle().await;

    let r = s
        .post("/api/v1/services/web/stop")
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.code(), "not_found");
    let r = s
        .post("/api/v1/services/web/stop")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    s.settle().await;
    assert_eq!(
        s.get("/api/v1/services/web")
            .session(&grace)
            .send()
            .await
            .json()["state"],
        "stopped"
    );
    let r = s
        .post("/api/v1/services/web/start")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = s
        .post("/api/v1/services/web/restart")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = s
        .get(&format!("/api/v1/services/{id}/events"))
        .session(&grace)
        .send()
        .await;
    let kinds: Vec<String> = r
        .json()
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap().to_string())
        .collect();
    assert!(kinds.contains(&"stopped".to_string()), "{kinds:?}");

    let r = s
        .req(Method::DELETE, "/api/v1/services/web")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(
        s.get(&format!("/api/v1/services/{id}"))
            .session(&grace)
            .send()
            .await
            .code(),
        "not_found"
    );
    // The name is free again.
    create(&s, &grace, web("web")).await;
}

#[tokio::test]
async fn service_logs_are_prefixed_by_replica() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let mut spec = web("web");
    spec["replicas"] = json!(2);
    let svc = create(&s, &grace, spec).await;
    let id = svc["id"].as_str().unwrap().to_string();
    s.settle().await;
    s.run_pods("grace", &id).await;
    s.cluster
        .log("quark-grace", &format!("{id}-1-0"), "GET /\n")
        .unwrap();
    s.cluster
        .log("quark-grace", &format!("{id}-1-1"), "GET /health\n")
        .unwrap();
    let r = s
        .get("/api/v1/services/web/logs")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(
        r.text().contains("[r0] GET /\n") && r.text().contains("[r1] GET /health"),
        "{}",
        r.text()
    );
    let r = s
        .get("/api/v1/services/web/logs?replica=1")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.text(), "GET /health\n");
}

#[tokio::test]
async fn a_followed_service_log_goes_on_when_its_container_starts_again() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let svc = create(&s, &grace, web("web")).await;
    let id = svc["id"].as_str().unwrap().to_string();
    s.settle().await;
    s.run_pods("grace", &id).await;
    let pod = format!("{id}-1-0");
    s.cluster.log("quark-grace", &pod, "GET /\n").unwrap();
    let mut stream = s
        .get("/api/v1/services/web/logs?follow=true")
        .session(&grace)
        .stream()
        .await;
    assert_eq!(stream.status, 200);
    assert_eq!(
        stream.read_until("GET /", Duration::from_secs(5)).await,
        "GET /\n"
    );

    // The container crashes, and the node starts it again a moment later with a new log.
    s.cluster.finish("quark-grace", &pod, 1).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.cluster.set_running("quark-grace", &pod).unwrap();
    s.cluster.log("quark-grace", &pod, "up again\n").unwrap();
    assert_eq!(
        stream.read_until("up again", Duration::from_secs(10)).await,
        "GET /\nup again\n"
    );

    // The stream ends when the service does.
    let r = s
        .req(Method::DELETE, "/api/v1/services/web")
        .session(&grace)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    s.settle().await;
    assert!(stream.ends_within(Duration::from_secs(10)).await);
}
