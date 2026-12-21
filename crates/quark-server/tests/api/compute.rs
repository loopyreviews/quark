//! The Compute routes: nodes and their settings, capacity and usage, and who may see what.

use super::*;

#[tokio::test]
async fn nodes_and_capacity() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let r = s.get("/api/v1/nodes").session(&grace).send().await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()[0]["name"], "node-a");
    let r = s.get("/api/v1/nodes/node-a").session(&grace).send().await;
    assert_eq!(r.status, 200);
    assert_eq!(
        s.get("/api/v1/nodes/node-z")
            .session(&grace)
            .send()
            .await
            .code(),
        "not_found"
    );
    let r = s.get("/api/v1/capacity").session(&grace).send().await;
    assert_eq!(r.status, 200, "{}", r.text());

    // Only an admin changes a node; the change applies on the next pass.
    let patch = json!({"schedulable": false});
    let r = s
        .req(Method::PATCH, "/api/v1/nodes/node-a")
        .session(&grace)
        .json(patch.clone())
        .send()
        .await;
    assert_eq!(r.code(), "forbidden");
    let r = s
        .req(Method::PATCH, "/api/v1/nodes/node-a")
        .session(&ada)
        .json(patch)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        s.last_audit("node.update").await.target.as_deref(),
        Some("node-a")
    );
    let r = s.post("/api/v1/jobs").session(&grace).json(json!({"name": "t", "image": "registry.example.com/x:1", "resources": {"cpu": "1", "memory": "1Gi"}})).send().await;
    let id = r.json()["id"].as_str().map(str::to_string);
    s.settle().await;
    if let Some(id) = id {
        let r = s
            .get(&format!("/api/v1/jobs/{id}"))
            .session(&grace)
            .send()
            .await;
        assert_eq!(r.json()["state"], "queued", "{}", r.text());
    }
}

#[tokio::test]
async fn usage_is_the_callers_unless_an_admin_asks() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let r = s.get("/api/v1/usage").session(&grace).send().await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["week"]["used"], 0.0);
    assert_eq!(
        s.get("/api/v1/usage?user=ada")
            .session(&grace)
            .send()
            .await
            .code(),
        "forbidden"
    );
    assert_eq!(
        s.get("/api/v1/usage?user=grace")
            .session(&ada)
            .send()
            .await
            .status,
        200
    );
    assert_eq!(
        s.get("/api/v1/usage/users")
            .session(&grace)
            .send()
            .await
            .code(),
        "forbidden"
    );
    let r = s.get("/api/v1/usage/users").session(&ada).send().await;
    assert_eq!(r.json().as_array().unwrap().len(), 2, "{}", r.text());
    let r = s.get("/api/v1/usage/nodes").session(&grace).send().await;
    assert_eq!(r.status, 200, "{}", r.text());

    for group in ["user", "node", "kind", "workload"] {
        let r = s
            .get(&format!("/api/v1/usage/series?group={group}"))
            .session(&grace)
            .send()
            .await;
        assert_eq!(r.status, 200, "{group}: {}", r.text());
        assert_eq!(r.json()["group"], group);
    }
    let r = s
        .get("/api/v1/usage/series?step=60")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "validation_failed", "{}", r.text());
    let r = s
        .get("/api/v1/usage/series?group=planet")
        .session(&grace)
        .send()
        .await;
    assert!(
        matches!(r.code().as_str(), "invalid_request" | "validation_failed"),
        "{}",
        r.text()
    );
}

#[tokio::test]
async fn info_reports_only_what_works() {
    let s = Server::start_with(|c| {
        c.metrics.prometheus_url = Some("http://prometheus.example.com".parse().unwrap());
    })
    .await;
    let ada = s.setup().await;
    let r = s.get("/api/v1/info").session(&ada).send().await;
    assert_eq!(r.json()["registry"]["push_host"], "localhost:8080");
    let f = &r.json()["features"];
    // Prometheus is configured, but no module serves metrics yet; no node offers a native runtime
    // and no integration offers a domain.
    assert_eq!(
        (
            f["metrics"].as_bool(),
            f["native_runtime"].as_bool(),
            f["public_services"].as_bool()
        ),
        (Some(false), Some(false), Some(false)),
        "{f}"
    );
}
