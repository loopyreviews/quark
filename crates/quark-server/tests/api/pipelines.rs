//! `/apply` and the Pipelines routes: all or nothing, names resolved to ids, dry runs, replace,
//! cancel and delete.

use super::*;

fn manifest(pipeline: &str) -> Value {
    json!({
        "pipeline": pipeline,
        "jobs": [
            {"name": "prep", "image": "registry.example.com/team/work:1", "resources": {"cpu": "1", "memory": "1Gi"}},
            {"name": "train", "image": "registry.example.com/team/work:1", "resources": {"cpu": "2", "memory": "2Gi"}, "after": ["prep"]},
        ],
        "services": [
            {"name": "board", "image": "registry.example.com/team/web:1", "port": 8080, "resources": {"cpu": "500m", "memory": "512Mi"}},
        ],
    })
}

#[tokio::test]
async fn apply_creates_everything_with_names_resolved() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;

    let r = s
        .post("/api/v1/apply?dry_run=true")
        .session(&grace)
        .json(manifest("exp"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["jobs"].as_array().unwrap().len(), 2);
    assert!(
        s.state
            .store
            .list_jobs(&Default::default())
            .await
            .unwrap()
            .is_empty()
    );

    let r = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(manifest("exp"))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let applied = r.json();
    let prep = applied["jobs"][0]["id"].as_str().unwrap();
    assert_eq!(applied["jobs"][1]["spec"]["after"][0], prep);
    assert_eq!(applied["services"][0]["state"], "deploying");

    let r = s.get("/api/v1/pipelines/exp").session(&grace).send().await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["jobs"].as_array().unwrap().len(), 2);
    let r = s.get("/api/v1/pipelines").session(&grace).send().await;
    assert_eq!(r.json()["items"][0]["name"], "exp");
    let r = s.get("/api/v1/pipelines/exp").session(&ada).send().await;
    assert_eq!(r.code(), "not_found", "a pipeline name is the caller's own");
    let r = s
        .get("/api/v1/pipelines/exp?user=grace")
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
}

#[tokio::test]
async fn a_plan_prices_the_jobs_together_and_names_them_as_the_manifest_does() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let r = s
        .post("/api/v1/apply?dry_run=true")
        .session(&grace)
        .json(manifest("exp"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let plan = r.json();
    let cost = |item: &Value| item["estimate"]["max_cost"].as_f64().unwrap();
    let jobs: f64 = plan["jobs"].as_array().unwrap().iter().map(cost).sum();
    let board = &plan["services"][0];
    assert!(jobs > 0.0 && cost(board) > 0.0, "{plan}");
    // `max_cost` is the most the jobs can cost. The service is not folded into it: it is priced
    // by the hour, and by its own estimate.
    assert!(
        (plan["max_cost"].as_f64().unwrap() - jobs).abs() < 1e-6,
        "{plan}"
    );
    assert_eq!(plan["service_rate"], board["estimate"]["rate"]);
    // Nothing exists yet, so a job that waits for another is told so by the other's name.
    let warnings = plan["jobs"][1]["estimate"]["warnings"].to_string();
    assert!(
        warnings.contains("This job is waiting for prep to finish."),
        "{warnings}"
    );

    // An apply's plan reads the same.
    let r = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(manifest("exp"))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let applied = r.json();
    assert!(
        (applied["plan"]["max_cost"].as_f64().unwrap() - jobs).abs() < 1e-6,
        "{applied}"
    );
    let warnings = applied["plan"]["jobs"][1]["estimate"]["warnings"].to_string();
    assert!(
        warnings.contains("waiting for prep to finish"),
        "{warnings}"
    );
}

#[tokio::test]
async fn one_bad_item_creates_nothing() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let mut m = manifest("exp");
    m["jobs"][1]["resources"]["cpu"] = json!("0");
    m["jobs"][1]["after"] = json!(["nowhere"]);
    let r = s.post("/api/v1/apply").session(&grace).json(m).send().await;
    assert_eq!(r.code(), "validation_failed", "{}", r.text());
    let fields: Vec<String> = r.json()["error"]["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["field"].as_str().unwrap().to_string())
        .collect();
    assert!(
        fields.iter().all(|f| f.starts_with("jobs[1]")),
        "{fields:?}"
    );
    assert!(
        s.state
            .store
            .list_jobs(&Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    let r = s.get("/api/v1/services").session(&grace).send().await;
    assert!(r.json()["items"].as_array().unwrap().is_empty());

    // Parts no module provides are not configured.
    let mut m = manifest("exp");
    m["dashboards"] = json!([{"name": "loss", "target": {"job": "train"}, "charts": [{"title": "Loss", "query": "loss{job=\"$job\"}"}]}]);
    let r = s.post("/api/v1/apply").session(&grace).json(m).send().await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (501, "not_configured"),
        "{}",
        r.text()
    );
    assert!(r.json()["error"]["hint"].is_string(), "{}", r.text());
    assert!(
        s.state
            .store
            .list_jobs(&Default::default())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn replace_cancel_and_delete() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let first = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(manifest("exp"))
        .send()
        .await
        .json();
    let old = first["jobs"][0]["id"].as_str().unwrap().to_string();

    // A second apply of the same name and the same services is a conflict without replace.
    let r = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(manifest("exp"))
        .send()
        .await;
    assert_eq!(r.code(), "conflict", "{}", r.text());
    let r = s
        .post("/api/v1/apply?replace=true")
        .session(&grace)
        .json(manifest("exp"))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let r = s
        .get(&format!("/api/v1/jobs/{old}"))
        .session(&grace)
        .send()
        .await;
    assert!(
        r.status == 404 || r.json()["state"] == "cancelled",
        "{}",
        r.text()
    );

    let r = s
        .post("/api/v1/pipelines/exp/cancel")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(
        r.json()["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["state"] == "cancelled"),
        "{}",
        r.text()
    );
    s.settle().await;
    let r = s
        .req(Method::DELETE, "/api/v1/pipelines/exp")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    s.settle().await;
    assert_eq!(
        s.get("/api/v1/pipelines/exp")
            .session(&grace)
            .send()
            .await
            .code(),
        "not_found"
    );
}
