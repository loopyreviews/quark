//! The Jobs routes and the queue: submission and its errors, who sees what, changes while queued,
//! cancel, retry, delete, logs and events.

use super::*;

fn train(name: &str) -> Value {
    json!({
        "name": name, "image": "registry.example.com/team/train:1",
        "command": ["python", "train.py"], "args": ["--epochs", "3"],
        "env": {"MODE": "fast"}, "resources": {"cpu": "1", "memory": "1Gi"},
    })
}

async fn submit(s: &Server, who: &Session, spec: Value) -> Value {
    let r = s.post("/api/v1/jobs").session(who).json(spec).send().await;
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()
}

#[tokio::test]
async fn a_job_is_submitted_and_found_by_id_or_name() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("train")).await;
    assert_eq!(job["state"], "queued");
    assert_eq!(job["owner"], "grace");
    let id = job["id"].as_str().unwrap();
    assert_eq!(s.last_audit("job.submit").await.target.as_deref(), Some(id));

    for path in [
        format!("/api/v1/jobs/{id}"),
        "/api/v1/jobs/train".to_string(),
    ] {
        let r = s.get(&path).session(&grace).send().await;
        assert_eq!(r.status, 200, "{path}: {}", r.text());
        assert_eq!(r.json()["id"], id);
    }
    // A name is the caller's own: ada has no job called train.
    let r = s.get("/api/v1/jobs/train").session(&ada).send().await;
    assert_eq!((r.status, r.code().as_str()), (404, "not_found"));

    let r = s.get("/api/v1/jobs").session(&grace).send().await;
    assert_eq!(r.json()["items"].as_array().unwrap().len(), 1);
    let r = s
        .get("/api/v1/jobs?state=finished")
        .session(&grace)
        .send()
        .await;
    assert!(r.json()["items"].as_array().unwrap().is_empty());
    let r = s
        .get("/api/v1/jobs?state=sideways")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "validation_failed");
}

#[tokio::test]
async fn members_see_everyone_in_the_queue_but_not_their_secrets() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let linus = s.user(&ada, "linus", "member").await;
    let job = submit(&s, &grace, train("train")).await;
    let id = job["id"].as_str().unwrap();

    // Linus's own list is empty; the shared view shows grace's job without its private parts.
    let r = s.get("/api/v1/jobs").session(&linus).send().await;
    assert!(r.json()["items"].as_array().unwrap().is_empty());
    let r = s.get("/api/v1/jobs?all=true").session(&linus).send().await;
    let theirs = &r.json()["items"][0];
    assert_eq!(theirs["id"], id);
    for hidden in ["env", "command", "args", "secrets"] {
        let v = &theirs["spec"][hidden];
        assert!(
            v.is_null()
                || v.as_array().is_some_and(|a| a.is_empty())
                || v.as_object().is_some_and(|o| o.is_empty()),
            "{hidden}: {v}"
        );
    }
    let r = s
        .get(&format!("/api/v1/jobs/{id}"))
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert!(
        r.json()["spec"]["command"]
            .as_array()
            .is_none_or(|a| a.is_empty())
    );
    // Ada, an admin, sees everything.
    let r = s
        .get(&format!("/api/v1/jobs/{id}"))
        .session(&ada)
        .send()
        .await;
    assert_eq!(r.json()["spec"]["env"]["MODE"], "fast");

    // Linus may not read grace's logs or change her job.
    let r = s
        .get(&format!("/api/v1/jobs/{id}/logs"))
        .session(&linus)
        .send()
        .await;
    assert_eq!((r.status, r.code().as_str()), (403, "forbidden"));
    let r = s
        .post(&format!("/api/v1/jobs/{id}/cancel"))
        .session(&linus)
        .send()
        .await;
    assert_eq!(r.code(), "forbidden");
    let r = s
        .req(Method::PATCH, &format!("/api/v1/jobs/{id}"))
        .session(&linus)
        .json(json!({"held": true}))
        .send()
        .await;
    assert_eq!(r.code(), "forbidden");

    // The queue lists every waiting job, with why it waits.
    s.settle().await;
    let r = s.get("/api/v1/queue").session(&linus).send().await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains(id), "{}", r.text());
}

#[tokio::test]
async fn every_kind_of_problem_is_reported_with_its_code() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;

    // Validation: every field at once.
    let r = s.post("/api/v1/jobs").session(&grace).json(json!({"name": "Bad Name", "image": "registry.example.com/x:1", "resources": {"cpu": "0", "memory": "1Gi"}})).send().await;
    assert_eq!((r.status, r.code().as_str()), (422, "validation_failed"));
    assert!(
        r.json()["error"]["violations"].as_array().unwrap().len() >= 2,
        "{}",
        r.text()
    );

    // A reference that does not exist.
    let mut spec = train("b");
    spec["after"] = json!(["nothing-here"]);
    let r = s
        .post("/api/v1/jobs")
        .session(&grace)
        .json(spec)
        .send()
        .await;
    assert_eq!(r.code(), "validation_failed", "{}", r.text());
    let mut spec = train("c");
    spec["secrets"] = json!([{"name": "missing"}]);
    let r = s
        .post("/api/v1/jobs")
        .session(&grace)
        .json(spec)
        .send()
        .await;
    assert_eq!(r.code(), "validation_failed", "{}", r.text());

    // Policy: members may not ask for urgent.
    let mut spec = train("d");
    spec["priority"] = json!("urgent");
    let r = s
        .post("/api/v1/jobs")
        .session(&grace)
        .json(spec)
        .send()
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "policy_denied"),
        "{}",
        r.text()
    );

    // No node could ever hold it.
    let mut spec = train("e");
    spec["resources"] = json!({"cpu": "6", "memory": "1Gi"});
    spec["workers"] = json!(1);
    let r = s.post("/api/v1/jobs").session(&ada).json(json!({"name": "huge", "image": "registry.example.com/x:1", "resources": {"cpu": "64", "memory": "1Gi"}})).send().await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (422, "unschedulable"),
        "{}",
        r.text()
    );

    // The reservation alone is over the limit.
    let r = s
        .req(Method::PATCH, "/api/v1/users/grace")
        .session(&ada)
        .json(json!({"overrides": {"cu_weekly": 0.5}}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = s
        .post("/api/v1/jobs")
        .session(&grace)
        .json(train("f"))
        .send()
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (429, "quota_exceeded"),
        "{}",
        r.text()
    );

    // A dry run answers with the estimate and its violations instead.
    let r = s
        .post("/api/v1/jobs?dry_run=true")
        .session(&grace)
        .json(train("g"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(!r.json()["violations"].as_array().unwrap().is_empty());
    let r = s
        .post("/api/v1/estimate")
        .session(&ada)
        .json(train("h"))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["schedulable"], true);
    assert!(
        s.state
            .store
            .list_jobs(&Default::default())
            .await
            .unwrap()
            .is_empty(),
        "nothing was created"
    );
}

#[tokio::test]
async fn a_queued_job_can_be_changed_held_and_cancelled() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    submit(&s, &grace, train("first")).await;
    let job = submit(&s, &grace, train("second")).await;
    let id = job["id"].as_str().unwrap();

    let r = s
        .req(Method::PATCH, "/api/v1/jobs/second")
        .session(&grace)
        .json(json!({"held": true, "priority": "high", "after": ["first"]}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["held"], true);
    let r = s
        .req(Method::PATCH, "/api/v1/jobs/second")
        .session(&grace)
        .json(json!({"priority": "urgent"}))
        .send()
        .await;
    assert_eq!(r.code(), "policy_denied");
    let r = s
        .get(&format!("/api/v1/jobs/{id}/events"))
        .session(&grace)
        .send()
        .await;
    let events = r.json();
    let kinds: Vec<&str> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"changed"), "{kinds:?}");

    let r = s
        .post("/api/v1/jobs/second/cancel")
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["state"], "cancelled");
    // Cancelling again returns it unchanged; changing it now is a conflict.
    let r = s
        .post(&format!("/api/v1/jobs/{id}/cancel"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(
        (r.status, r.json()["state"].as_str()),
        (200, Some("cancelled"))
    );
    let r = s
        .req(Method::PATCH, &format!("/api/v1/jobs/{id}"))
        .session(&grace)
        .json(json!({"held": false}))
        .send()
        .await;
    assert_eq!(r.code(), "conflict");
}

#[tokio::test]
async fn retry_makes_a_new_job_and_delete_takes_only_finished_ones() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("train")).await;
    let id = job["id"].as_str().unwrap().to_string();

    let r = s
        .req(Method::DELETE, &format!("/api/v1/jobs/{id}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "conflict");
    s.post(&format!("/api/v1/jobs/{id}/cancel"))
        .session(&grace)
        .send()
        .await;

    let r = s
        .post(&format!("/api/v1/jobs/{id}/retry"))
        .session(&grace)
        .header("idempotency-key", "again-1")
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let again = r.json()["id"].as_str().unwrap().to_string();
    assert_ne!(again, id);
    let r = s
        .post(&format!("/api/v1/jobs/{id}/retry"))
        .session(&grace)
        .header("idempotency-key", "again-1")
        .send()
        .await;
    assert_eq!(r.header("idempotent-replayed"), Some("true"));
    assert_eq!(r.json()["id"], again.as_str());

    let r = s
        .req(Method::DELETE, &format!("/api/v1/jobs/{id}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    let r = s
        .get(&format!("/api/v1/jobs/{id}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "not_found");
}

#[tokio::test]
async fn logs_are_live_then_archived_and_follow_ends_with_the_job() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let mut spec = train("ddp");
    spec["workers"] = json!(2);
    let job = submit(&s, &grace, spec).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    s.run_pods("grace", &id).await;
    s.settle().await;
    for (i, line) in ["loss 0.9\n", "loss 0.7\n"].into_iter().enumerate() {
        s.cluster
            .log("quark-grace", &format!("{id}-1-{i}"), line)
            .unwrap();
    }

    let r = s
        .get(&format!("/api/v1/jobs/{id}/logs"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").unwrap().starts_with("text/plain"));
    let text = r.text();
    assert!(
        text.contains("[w0] loss 0.9") && text.contains("[w1] loss 0.7"),
        "{text}"
    );
    let r = s
        .get(&format!("/api/v1/jobs/{id}/logs?worker=1"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.text(), "loss 0.7\n");
    let r = s
        .get(&format!("/api/v1/jobs/{id}/logs?worker=5"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.code(), "validation_failed");

    // Following stays open while the job runs and ends after it does.
    let mut stream = s
        .get(&format!("/api/v1/jobs/{id}/logs?follow=true&worker=0"))
        .session(&grace)
        .stream()
        .await;
    assert_eq!(stream.status, 200);
    assert!(
        stream
            .read_until("loss 0.9", Duration::from_secs(5))
            .await
            .contains("loss 0.9")
    );
    s.cluster
        .log("quark-grace", &format!("{id}-1-0"), "done\n")
        .unwrap();
    assert!(
        stream
            .read_until("done", Duration::from_secs(5))
            .await
            .contains("done")
    );
    assert!(!stream.ends_within(Duration::from_millis(300)).await);
    s.finish_pods("grace", &id, 0).await;
    s.settle().await;
    assert!(stream.ends_within(Duration::from_secs(10)).await);

    // The pods are gone; the archive answers.
    let r = s
        .get(&format!("/api/v1/jobs/{id}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["state"], "succeeded");
    let r = s
        .get(&format!("/api/v1/jobs/{id}/logs?worker=0"))
        .session(&grace)
        .send()
        .await;
    assert!(
        r.text().contains("loss 0.9") && r.text().contains("done"),
        "{}",
        r.text()
    );
}
