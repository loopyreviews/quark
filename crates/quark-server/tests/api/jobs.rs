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

/// Opens a followed read of a job's log.
async fn follow(s: &Server, who: &Session, id: &str) -> Stream {
    let stream = s
        .get(&format!("/api/v1/jobs/{id}/logs?follow=true"))
        .session(who)
        .stream()
        .await;
    assert_eq!(stream.status, 200);
    // Read as it is written: a proxy that would collect it first is told not to.
    assert_eq!(stream.headers["x-accel-buffering"], "no");
    stream
}

#[tokio::test]
async fn a_log_followed_before_the_container_starts_begins_when_it_does() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("short")).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    let pod = format!("{id}-1-0");

    // The pod is there and its container is not: the node refuses to read a log.
    let mut stream = follow(&s, &grace, &id).await;
    assert!(!stream.ends_within(Duration::from_millis(1200)).await);

    s.run_pods("grace", &id).await;
    s.cluster.log("quark-grace", &pod, "step 1\n").unwrap();
    let text = stream.read_until("step 1", Duration::from_secs(5)).await;
    assert_eq!(text, "step 1\n");
    s.finish_pods("grace", &id, 0).await;
    s.settle().await;
    assert!(stream.ends_within(Duration::from_secs(10)).await);
}

#[tokio::test]
async fn a_job_over_before_its_follower_looks_again_still_hands_over_its_log() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("blink")).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    let pod = format!("{id}-1-0");
    let mut stream = follow(&s, &grace, &id).await;

    // It runs, writes and ends, and its log is archived and its pod deleted, between two looks.
    s.run_pods("grace", &id).await;
    s.cluster.log("quark-grace", &pod, "only line\n").unwrap();
    s.finish_pods("grace", &id, 0).await;
    s.settle().await;
    let r = s
        .get(&format!("/api/v1/jobs/{id}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["state"], "succeeded");

    let text = stream.read_until("only line", Duration::from_secs(5)).await;
    assert_eq!(text, "only line\n");
    assert!(stream.ends_within(Duration::from_secs(10)).await);
}

#[tokio::test]
async fn a_follower_of_a_pod_that_never_starts_is_let_go_with_it() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("stuck")).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    let mut stream = follow(&s, &grace, &id).await;
    assert!(!stream.ends_within(Duration::from_millis(700)).await);

    let r = s
        .post(&format!("/api/v1/jobs/{id}/cancel"))
        .session(&grace)
        .send()
        .await;
    assert!(r.status < 300, "{}", r.text());
    s.settle().await;
    assert!(stream.ends_within(Duration::from_secs(10)).await);
}

#[tokio::test]
async fn a_node_that_fails_to_read_a_log_is_waited_out_or_reported_without_its_words() {
    use quark_kube::{ClusterError, Operation};
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("quiet")).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    let pod = format!("{id}-1-0");
    let words = "open /var/node-a/pods/logs/main.log: no such file or directory";

    // Before the container starts, some nodes answer a failure of their own instead of a
    // refusal. Nothing is wrong yet: the reader waits, and reads nothing about it.
    s.cluster
        .fail_next(Operation::Logs, ClusterError::Unavailable(words.into()));
    let r = s
        .get(&format!("/api/v1/jobs/{id}/logs"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.text(), "");
    s.cluster
        .fail_next(Operation::Logs, ClusterError::Unavailable(words.into()));
    let mut stream = follow(&s, &grace, &id).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    s.run_pods("grace", &id).await;
    s.cluster.log("quark-grace", &pod, "step 1\n").unwrap();
    let text = stream.read_until("step 1", Duration::from_secs(5)).await;
    assert_eq!(text, "step 1\n");

    // Once it runs, a failed read is said to have failed, in Quark's words and not the node's.
    s.cluster
        .fail_next(Operation::Logs, ClusterError::Unavailable(words.into()));
    let r = s
        .get(&format!("/api/v1/jobs/{id}/logs"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(
        r.text(),
        format!("[quark] The log of {pod} cannot be read right now.\n")
    );
}

#[tokio::test]
async fn a_followed_job_is_sent_each_attempt_in_turn() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let mut spec = train("flaky");
    spec["retries"] = json!(1);
    let job = submit(&s, &grace, spec).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    let mut stream = follow(&s, &grace, &id).await;

    s.run_pods("grace", &id).await;
    s.cluster
        .log("quark-grace", &format!("{id}-1-0"), "try 1\n")
        .unwrap();
    let text = stream.read_until("try 1", Duration::from_secs(5)).await;
    assert_eq!(text, "try 1\n");
    s.finish_pods("grace", &id, 3).await;
    s.settle().await;
    let r = s
        .get(&format!("/api/v1/jobs/{id}"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(r.json()["state"], "queued", "{}", r.text());

    // The retry is admitted a while later. Its log comes on the stream the reader has open.
    assert!(!stream.ends_within(Duration::from_millis(1500)).await);
    s.settle().await;
    s.run_pods("grace", &id).await;
    s.cluster
        .log("quark-grace", &format!("{id}-2-0"), "try 2\n")
        .unwrap();
    let text = stream.read_until("try 2", Duration::from_secs(5)).await;
    assert_eq!(text, "try 1\ntry 2\n");
    s.finish_pods("grace", &id, 0).await;
    s.settle().await;
    assert!(stream.ends_within(Duration::from_secs(10)).await);

    // Naming an attempt reads that one alone, and following it ends with it.
    let mut first = s
        .get(&format!("/api/v1/jobs/{id}/logs?follow=true&attempt=1"))
        .session(&grace)
        .stream()
        .await;
    let text = first.read_until("try 2", Duration::from_secs(3)).await;
    assert_eq!(text, "try 1\n");
}

#[tokio::test]
async fn a_followed_log_the_cluster_cuts_short_is_read_on_without_a_gap() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("long")).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    s.run_pods("grace", &id).await;
    let pod = format!("{id}-1-0");
    s.cluster.log("quark-grace", &pod, "a\n").unwrap();
    let mut stream = follow(&s, &grace, &id).await;
    assert_eq!(stream.read_until("a", Duration::from_secs(5)).await, "a\n");

    // The node ends the stream while the container runs, and the container writes on.
    s.cluster.cut_logs("quark-grace", &pod, false).unwrap();
    s.cluster.log("quark-grace", &pod, "b\n").unwrap();
    assert_eq!(
        stream.read_until("b", Duration::from_secs(5)).await,
        "a\nb\n"
    );
    // The same when the stream breaks off with an error.
    s.cluster.cut_logs("quark-grace", &pod, true).unwrap();
    s.cluster.log("quark-grace", &pod, "c\n").unwrap();
    assert_eq!(
        stream.read_until("c", Duration::from_secs(5)).await,
        "a\nb\nc\n"
    );
    s.cluster.log("quark-grace", &pod, "d\n").unwrap();
    assert_eq!(
        stream.read_until("d", Duration::from_secs(5)).await,
        "a\nb\nc\nd\n"
    );
    s.finish_pods("grace", &id, 0).await;
    s.settle().await;
    assert!(stream.ends_within(Duration::from_secs(10)).await);
}

#[tokio::test]
async fn a_log_that_breaks_off_as_the_job_ends_is_finished_from_what_was_kept() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("last-words")).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    s.run_pods("grace", &id).await;
    let pod = format!("{id}-1-0");
    s.cluster.log("quark-grace", &pod, "a\n").unwrap();
    let mut stream = follow(&s, &grace, &id).await;
    assert_eq!(stream.read_until("a", Duration::from_secs(5)).await, "a\n");

    s.cluster.cut_logs("quark-grace", &pod, true).unwrap();
    s.cluster.log("quark-grace", &pod, "b\n").unwrap();
    s.finish_pods("grace", &id, 0).await;
    s.settle().await;
    assert_eq!(
        stream.read_until("b", Duration::from_secs(5)).await,
        "a\nb\n"
    );
    assert!(stream.ends_within(Duration::from_secs(10)).await);
}

#[tokio::test]
async fn a_follower_is_told_once_that_a_log_cannot_be_read_and_reads_on_when_it_can() {
    use quark_kube::{ClusterError, Operation};
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let job = submit(&s, &grace, train("patchy")).await;
    let id = job["id"].as_str().unwrap().to_string();
    s.settle().await;
    s.run_pods("grace", &id).await;
    let pod = format!("{id}-1-0");
    s.cluster.log("quark-grace", &pod, "a\n").unwrap();
    for _ in 0..2 {
        s.cluster.fail_next(
            Operation::Logs,
            ClusterError::Unavailable("dial tcp node-a:10250: connection refused".into()),
        );
    }
    let mut stream = follow(&s, &grace, &id).await;
    assert_eq!(
        stream.read_until("a\n", Duration::from_secs(10)).await,
        format!("[quark] The log of {pod} cannot be read right now.\na\n")
    );
}
