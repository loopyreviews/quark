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

fn stages(pipeline: &str, second: &str) -> Value {
    json!({
        "pipeline": pipeline,
        "jobs": [
            {"name": "prep", "image": "registry.example.com/team/work:1", "resources": {"cpu": "1", "memory": "1Gi"}},
            {"name": second, "image": "registry.example.com/team/work:1", "resources": {"cpu": "1", "memory": "1Gi"}, "after": ["prep"]},
        ],
    })
}

fn id_of(job: &Value) -> String {
    job["id"].as_str().unwrap().to_string()
}

/// Runs a job that is next in the queue to the end, with `code`.
async fn finish(s: &Server, id: &str, code: i32) {
    s.settle().await;
    s.run_pods("grace", id).await;
    s.settle().await;
    s.finish_pods("grace", id, code).await;
    s.settle().await;
}

/// The pipeline's state, and its jobs as (name, id, state).
async fn read(s: &Server, who: &Session, name: &str) -> (String, Vec<(String, String, String)>) {
    let r = s
        .get(&format!("/api/v1/pipelines/{name}"))
        .session(who)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let p = r.json();
    let text = |v: &Value| v.as_str().unwrap().to_string();
    let jobs = p["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| (text(&j["spec"]["name"]), text(&j["id"]), text(&j["state"])))
        .collect();
    (text(&p["state"]), jobs)
}

#[tokio::test]
async fn a_pipeline_is_its_newest_work() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let first = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(stages("exp", "score"))
        .send()
        .await;
    assert_eq!(first.status, 201, "{}", first.text());
    let first = first.json();
    let (prep, score) = (id_of(&first["jobs"][0]), id_of(&first["jobs"][1]));

    // While its jobs have not finished, the name is not applied again without a replace: the
    // new jobs would take the place of ones that still run.
    let r = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(stages("exp", "score"))
        .send()
        .await;
    assert_eq!(r.code(), "conflict", "{}", r.text());
    assert!(
        r.message().contains(&format!("prep ({prep})")),
        "{}",
        r.text()
    );
    assert!(
        r.json()["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("--replace"),
        "{}",
        r.text()
    );
    let r = s
        .post("/api/v1/apply?dry_run=true")
        .session(&grace)
        .json(stages("exp", "score"))
        .send()
        .await;
    assert_eq!(r.code(), "conflict", "a dry run says what the apply would");

    // The first run: the data is prepared, and scoring fails.
    finish(&s, &prep, 0).await;
    finish(&s, &score, 1).await;
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "failed");
    assert_eq!(jobs.len(), 2);

    // Fixed and applied again, the pipeline is the new jobs and nothing of the old run.
    let second = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(stages("exp", "score"))
        .send()
        .await;
    assert_eq!(second.status, 201, "{}", second.text());
    let second = second.json();
    let (prep2, score2) = (id_of(&second["jobs"][0]), id_of(&second["jobs"][1]));
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "running");
    assert_eq!(
        jobs.iter().map(|j| j.1.as_str()).collect::<Vec<_>>(),
        [prep2.as_str(), score2.as_str()]
    );
    finish(&s, &prep2, 0).await;
    finish(&s, &score2, 0).await;
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "succeeded", "{jobs:?}");
    assert_eq!(jobs.len(), 2);
    // The run that failed is still there to read.
    let r = s
        .get(&format!("/api/v1/jobs/{score}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["state"], "failed", "{}", r.text());

    // A stage submitted again under its name takes the stage's place, whatever became of the
    // job before it.
    s.advance(60);
    let r = s
        .post(&format!("/api/v1/jobs/{score2}/retry"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let score3 = id_of(&r.json());
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "running");
    assert_eq!(
        jobs.iter().map(|j| j.1.as_str()).collect::<Vec<_>>(),
        [prep2.as_str(), score3.as_str()]
    );
    finish(&s, &score3, 2).await;
    assert_eq!(read(&s, &grace, "exp").await.0, "failed");
    s.advance(60);
    let r = s
        .post(&format!("/api/v1/jobs/{score3}/retry"))
        .session(&grace)
        .send()
        .await;
    let score4 = id_of(&r.json());
    finish(&s, &score4, 0).await;
    assert_eq!(read(&s, &grace, "exp").await.0, "succeeded");

    // A manifest without jobs adds to the pipeline and leaves its jobs as they are.
    let r = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(json!({"pipeline": "exp", "services": [
            {"name": "board", "image": "registry.example.com/team/web:1", "port": 8080, "resources": {"cpu": "500m", "memory": "512Mi"}},
        ]}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!((state.as_str(), jobs.len()), ("succeeded", 2));

    // A manifest whose stages changed: the stage it no longer has is not the pipeline's.
    let third = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(stages("exp", "grade"))
        .send()
        .await;
    assert_eq!(third.status, 201, "{}", third.text());
    let (_, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(
        jobs.iter().map(|j| j.0.as_str()).collect::<Vec<_>>(),
        ["prep", "grade"]
    );

    // Deleting the pipeline removes its history with it.
    let r = s
        .req(Method::DELETE, "/api/v1/pipelines/exp")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    s.settle().await;
    for old in [&prep, &score, &score2, &score4] {
        let r = s
            .get(&format!("/api/v1/jobs/{old}"))
            .session(&grace)
            .send()
            .await;
        assert_eq!(r.status, 404, "{}", r.text());
    }
}

#[tokio::test]
async fn a_stage_run_again_waits_for_the_stages_as_they_are_now() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let first = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(stages("exp", "score"))
        .send()
        .await
        .json();
    let (prep, score) = (id_of(&first["jobs"][0]), id_of(&first["jobs"][1]));
    // The first stage fails, and what waited for it fails with it at the queue's next pass.
    finish(&s, &prep, 1).await;
    s.settle().await;
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "failed");
    assert_eq!(jobs[1].2, "failed", "{jobs:?}");
    let r = s
        .get(&format!("/api/v1/jobs/{score}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["reason"], "dependency_failed", "{}", r.text());

    // Both are run again, in order. The second waits for the first's new job, not for the one
    // that failed.
    let retry = |id: String| {
        let (s, grace) = (&s, &grace);
        async move {
            let r = s
                .post(&format!("/api/v1/jobs/{id}/retry"))
                .session(grace)
                .send()
                .await;
            assert_eq!(r.status, 201, "{}", r.text());
            r.json()
        }
    };
    let prep2 = id_of(&retry(prep.clone()).await);
    s.advance(1);
    let score2 = retry(score.clone()).await;
    assert_eq!(score2["spec"]["after"], json!([prep2]), "{score2}");
    let score2 = id_of(&score2);
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "running");
    assert_eq!(
        jobs.iter().map(|j| j.1.as_str()).collect::<Vec<_>>(),
        [prep2.as_str(), score2.as_str()]
    );
    finish(&s, &prep2, 0).await;
    finish(&s, &score2, 0).await;
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "succeeded", "{jobs:?}");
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
