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

/// A job of the pipeline as the API shows it.
async fn job(s: &Server, who: &Session, id: &str) -> Value {
    let r = s
        .get(&format!("/api/v1/jobs/{id}"))
        .session(who)
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()
}

async fn retry(s: &Server, who: &Session, id: &str) -> Value {
    let r = s
        .post(&format!("/api/v1/jobs/{id}/retry"))
        .session(who)
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()
}

/// The id of the job that holds the stage `name` now.
fn holder(jobs: &[(String, String, String)], name: &str) -> String {
    jobs.iter()
        .find(|j| j.0 == name)
        .unwrap_or_else(|| panic!("no stage {name} in {jobs:?}"))
        .1
        .clone()
}

fn chain(pipeline: &str) -> Value {
    let job = |name: &str, after: Value| {
        json!({"name": name, "image": "registry.example.com/team/work:1",
               "resources": {"cpu": "1", "memory": "1Gi"}, "after": after})
    };
    let mut notify = job("notify", json!(["prep"]));
    notify["after_policy"] = json!("finished");
    json!({
        "pipeline": pipeline,
        "jobs": [
            job("prep", json!([])),
            job("train", json!(["prep"])),
            job("score", json!(["train"])),
            // Runs whether or not prep succeeded, and one that waits for nothing.
            notify,
            job("lint", json!([])),
        ],
    })
}

#[tokio::test]
async fn a_stage_run_again_takes_what_waited_for_it_along() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let first = s
        .post("/api/v1/apply")
        .session(&grace)
        .json(chain("exp"))
        .send()
        .await;
    assert_eq!(first.status, 201, "{}", first.text());
    let (_, at_first) = read(&s, &grace, "exp").await;
    let id = |name: &str| holder(&at_first, name);
    let (prep, train, score) = (id("prep"), id("train"), id("score"));

    // The first stage fails, and what waited for it to succeed fails with it at the queue's next
    // pass, all the way down.
    finish(&s, &prep, 1).await;
    s.settle().await;
    for down in [&train, &score] {
        let j = job(&s, &grace, down).await;
        assert_eq!(
            (j["state"].as_str(), j["reason"].as_str()),
            (Some("failed"), Some("dependency_failed")),
            "{j}"
        );
    }

    // Running the stage again runs them again after it, each waiting for the job that holds the
    // stage before it now: nobody has to retry them one by one, in the right order.
    s.advance(1);
    let prep2 = id_of(&retry(&s, &grace, &prep).await);
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "running", "{jobs:?}");
    let (train2, score2) = (holder(&jobs, "train"), holder(&jobs, "score"));
    assert_eq!(holder(&jobs, "prep"), prep2);
    assert!(train2 != train && score2 != score, "{jobs:?}");
    assert_eq!(
        job(&s, &grace, &train2).await["spec"]["after"],
        json!([prep2])
    );
    assert_eq!(
        job(&s, &grace, &score2).await["spec"]["after"],
        json!([train2])
    );
    // What did not wait for it to succeed, or did not wait at all, is the job it was.
    assert_eq!(holder(&jobs, "notify"), id("notify"));
    assert_eq!(holder(&jobs, "lint"), id("lint"));
    // The job says why it is there.
    let events = s
        .get(&format!("/api/v1/jobs/{train2}/events"))
        .session(&grace)
        .send()
        .await;
    assert_eq!(events.status, 200, "{}", events.text());
    assert!(
        events.text().contains(&format!(
            "Submitted again because prep ({prep2}), which it waits for, was run again."
        )),
        "{}",
        events.text()
    );

    for id in [&prep2, &train2, &score2, &id("notify"), &id("lint")] {
        finish(&s, id, 0).await;
    }
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "succeeded", "{jobs:?}");
    // The ones that were replaced are the pipeline's history, and nothing ran twice.
    let all = s
        .get("/api/v1/jobs?pipeline=exp&limit=100")
        .session(&grace)
        .send()
        .await
        .json();
    assert_eq!(all["items"].as_array().unwrap().len(), 8, "{all}");

    // A stage that succeeded and is run again takes nothing along: what came after it did its
    // work, and stays.
    let prep3 = id_of(&retry(&s, &grace, &prep2).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(holder(&jobs, "prep"), prep3);
    assert_eq!(
        (holder(&jobs, "train"), holder(&jobs, "score")),
        (train2, score2)
    );
}

/// Stop and start: a stage that is cancelled while others wait for it, and started again before
/// or after the queue has failed them.
#[tokio::test]
async fn a_stage_stopped_and_started_again_brings_back_what_waited() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    for (pipeline, queue_saw_it) in [("early", false), ("late", true)] {
        let r = s
            .post("/api/v1/apply")
            .session(&grace)
            .json(chain(pipeline))
            .send()
            .await;
        assert_eq!(r.status, 201, "{}", r.text());
        let (_, at_first) = read(&s, &grace, pipeline).await;
        let id = |name: &str| holder(&at_first, name);
        let (prep, train, score) = (id("prep"), id("train"), id("score"));
        finish(&s, &prep, 0).await;
        s.settle().await;
        s.run_pods("grace", &train).await;
        s.settle().await;
        assert_eq!(job(&s, &grace, &train).await["state"], "running");

        // Stopped while it runs: its pods are told to stop, and it is over once they have.
        let r = s
            .post(&format!("/api/v1/jobs/{train}/cancel"))
            .session(&grace)
            .send()
            .await;
        assert!(r.status < 300, "{}", r.text());
        if queue_saw_it {
            s.settle().await;
            s.settle().await;
            assert_eq!(job(&s, &grace, &train).await["state"], "cancelled");
            assert_eq!(job(&s, &grace, &score).await["reason"], "dependency_failed");
        } else {
            // Started again at once: the stage after it still waits, and would fail at the
            // queue's next pass.
            assert_eq!(job(&s, &grace, &score).await["state"], "queued");
        }

        s.advance(1);
        let train2 = id_of(&retry(&s, &grace, &train).await);
        let (_, jobs) = read(&s, &grace, pipeline).await;
        let score2 = holder(&jobs, "score");
        assert_eq!(holder(&jobs, "train"), train2, "{pipeline}");
        assert_ne!(score2, score, "{pipeline}: {jobs:?}");
        assert_eq!(
            job(&s, &grace, &score2).await["spec"]["after"],
            json!([train2]),
            "{pipeline}"
        );
        s.settle().await;
        s.settle().await;
        // The pipeline goes on as it would have.
        for id in [&train2, &score2, &id("notify"), &id("lint")] {
            finish(&s, id, 0).await;
        }
        let (state, jobs) = read(&s, &grace, pipeline).await;
        assert_eq!(state, "succeeded", "{pipeline}: {jobs:?}");
        // The job that waited in vain ended as the queue ends such jobs, and ran nothing.
        let old = job(&s, &grace, &score).await;
        assert_eq!(
            (old["state"].as_str(), old["reason"].as_str()),
            (Some("failed"), Some("dependency_failed")),
            "{pipeline}: {old}"
        );
    }
}

async fn apply_join(s: &Server, grace: &Session) -> (String, String, String) {
    let job_spec = |name: &str, after: Value| {
        json!({"name": name, "image": "registry.example.com/team/work:1",
               "resources": {"cpu": "1", "memory": "1Gi"}, "after": after})
    };
    let r = s
        .post("/api/v1/apply")
        .session(grace)
        .json(json!({"pipeline": "exp", "jobs": [
            job_spec("left", json!([])),
            job_spec("right", json!([])),
            job_spec("join", json!(["left", "right"])),
        ]}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let (_, at_first) = read(s, grace, "exp").await;
    let id = |name: &str| holder(&at_first, name);
    (id("left"), id("right"), id("join"))
}

/// A stage that waits for two others is run again only when neither is down, and says so.
#[tokio::test]
async fn a_stage_that_waits_for_two_runs_again_when_both_can() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let (left, right, join) = apply_join(&s, &grace).await;
    finish(&s, &left, 1).await;
    finish(&s, &right, 1).await;
    s.settle().await;
    assert_eq!(job(&s, &grace, &join).await["reason"], "dependency_failed");

    // One of the two again: the other is still down, so the stage after them would only fail
    // again. It stays, and its events say what it is waiting for.
    s.advance(1);
    let left2 = id_of(&retry(&s, &grace, &left).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(holder(&jobs, "join"), join, "{jobs:?}");
    let events = s
        .get(&format!("/api/v1/jobs/{join}/events"))
        .session(&grace)
        .send()
        .await
        .text();
    assert!(
        events.contains(&format!(
            "Not run again with left ({left2}): it also waits for right ({right}), which did not succeed."
        )),
        "{events}"
    );

    // The other again: now it can run, after both as they are now.
    s.advance(1);
    let right2 = id_of(&retry(&s, &grace, &right).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    let join2 = holder(&jobs, "join");
    assert_ne!(join2, join, "{jobs:?}");
    assert_eq!(
        job(&s, &grace, &join2).await["spec"]["after"],
        json!([left2, right2])
    );
    for id in [&left2, &right2, &join2] {
        finish(&s, id, 0).await;
    }
    let (state, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(state, "succeeded", "{jobs:?}");
}

#[tokio::test]
async fn a_join_skipped_on_both_sides_recovers_from_an_older_failure() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let (left, right, join) = apply_join(&s, &grace).await;
    finish(&s, &left, 1).await;
    finish(&s, &right, 1).await;
    s.settle().await;
    assert_eq!(job(&s, &grace, &join).await["reason"], "dependency_failed");

    // Each retry leaves join behind because the other side is still down.
    let left2 = id_of(&retry(&s, &grace, &left).await);
    finish(&s, &left2, 1).await;
    let right2 = id_of(&retry(&s, &grace, &right).await);
    assert_eq!(holder(&read(&s, &grace, "exp").await.1, "join"), join);

    let left3 = id_of(&retry(&s, &grace, &left2).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    let join2 = holder(&jobs, "join");
    assert_ne!(join2, join);
    assert_eq!(
        job(&s, &grace, &join2).await["spec"]["after"],
        json!([left3, right2])
    );
}

async fn set_held(s: &Server, who: &Session, id: &str, held: bool) {
    let r = s
        .req(Method::PATCH, &format!("/api/v1/jobs/{id}"))
        .session(who)
        .json(json!({"held": held}))
        .send()
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["held"] == true, held);
}

/// Run prep and train again while score stays on hold, still waiting for the first train.
async fn chain_with_score_on_hold(s: &Server, grace: &Session) -> (String, String, String) {
    let r = s
        .post("/api/v1/apply")
        .session(grace)
        .json(chain("exp"))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let (_, first) = read(s, grace, "exp").await;
    let (prep, train, score) = (
        holder(&first, "prep"),
        holder(&first, "train"),
        holder(&first, "score"),
    );
    set_held(s, grace, &score, true).await;
    finish(s, &prep, 1).await;
    s.settle().await;
    assert_eq!(job(s, grace, &train).await["reason"], "dependency_failed");
    let prep2 = id_of(&retry(s, grace, &prep).await);
    let (_, jobs) = read(s, grace, "exp").await;
    let train2 = holder(&jobs, "train");
    assert_ne!(train2, train);
    assert_eq!(holder(&jobs, "score"), score);
    assert_eq!(job(s, grace, &score).await["spec"]["after"], json!([train]));
    (prep2, train2, score)
}

#[tokio::test]
async fn a_chain_recovers_when_score_waited_for_train_two_retries_ago() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let (prep2, train2, score) = chain_with_score_on_hold(&s, &grace).await;
    finish(&s, &prep2, 1).await;
    s.settle().await;
    let prep3 = id_of(&retry(&s, &grace, &prep2).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    let train3 = holder(&jobs, "train");
    assert_ne!(train3, train2);
    finish(&s, &prep3, 1).await;
    set_held(&s, &grace, &score, false).await;
    s.settle().await;
    assert_eq!(job(&s, &grace, &score).await["reason"], "dependency_failed");

    let prep4 = id_of(&retry(&s, &grace, &prep3).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    let (train4, score2) = (holder(&jobs, "train"), holder(&jobs, "score"));
    assert_ne!(train4, train3);
    assert_ne!(score2, score);
    assert_eq!(
        job(&s, &grace, &train4).await["spec"]["after"],
        json!([prep4])
    );
    assert_eq!(
        job(&s, &grace, &score2).await["spec"]["after"],
        json!([train4])
    );
}

#[tokio::test]
async fn retrying_twice_recovers_a_queued_dependent_only_once() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let (prep2, train2, score) = chain_with_score_on_hold(&s, &grace).await;
    finish(&s, &prep2, 0).await;
    finish(&s, &train2, 1).await;
    set_held(&s, &grace, &score, false).await;

    // Before the queue sees the old failure, score is queued but cannot succeed.
    let train3 = id_of(&retry(&s, &grace, &train2).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    let score2 = holder(&jobs, "score");
    assert_ne!(score2, score);
    let queued = job(&s, &grace, &score2).await;
    assert_eq!(queued["state"], "queued");
    assert_eq!(queued["spec"]["after"], json!([train3]));

    // Its new dependency is still viable, even when another job takes that stage.
    let train4 = id_of(&retry(&s, &grace, &train3).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(holder(&jobs, "train"), train4);
    assert_eq!(holder(&jobs, "score"), score2);
}

#[tokio::test]
async fn a_held_dependent_waits_until_released_even_across_retries() {
    let s = Server::start().await;
    let ada = s.setup().await;
    let grace = s.user(&ada, "grace", "member").await;
    let (prep2, train2, score) = chain_with_score_on_hold(&s, &grace).await;
    finish(&s, &prep2, 0).await;
    finish(&s, &train2, 1).await;
    let train3 = id_of(&retry(&s, &grace, &train2).await);
    finish(&s, &train3, 0).await;
    let (_, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(holder(&jobs, "score"), score);
    assert_eq!(job(&s, &grace, &score).await["held"], true);

    // After release it still waits for the failed first train. A new job waiting for the
    // successful third train has no such problem.
    set_held(&s, &grace, &score, false).await;
    s.settle().await;
    assert_eq!(job(&s, &grace, &score).await["reason"], "dependency_failed");
    assert_eq!(job(&s, &grace, &train3).await["state"], "succeeded");
    let mut report = stages("exp", "report")["jobs"][1].clone();
    report["pipeline"] = json!("exp");
    report["after"] = json!([train3]);
    let r = s
        .post("/api/v1/jobs")
        .session(&grace)
        .json(report)
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let train4 = id_of(&retry(&s, &grace, &train3).await);
    let (_, jobs) = read(&s, &grace, "exp").await;
    assert_eq!(holder(&jobs, "report"), id_of(&r.json()));
    let score2 = holder(&jobs, "score");
    assert_ne!(score2, score);
    assert_eq!(
        job(&s, &grace, &score2).await["spec"]["after"],
        json!([train4])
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

#[tokio::test]
async fn plan_lists_pages_addresses_and_missing_secrets_without_writing() {
    let s = Server::start_with(|c| {
        c.gateway.private_url = Some("https://{label}.example.com".into());
        c.metrics.prometheus_url = Some("http://localhost:1".parse().unwrap());
    })
    .await;
    let ada = s.setup().await;
    let mut m = manifest("exp");
    m["dashboards"] = json!([{"name":"loss", "target":{"job":"train"}, "charts":[{"title":"Loss","query":"up"}]}]);
    m["controls"] = json!([{"name":"buttons","jobs":["train"],"actions":["start","stop"]}]);
    let mut bad = m.clone();
    bad["jobs"][0]["secrets"] = json!([{"name":"data-key"}]);
    bad["services"][0]["secrets"] = json!([{"name":"data-key"}]);
    bad["services"][0]["expose"] = json!({"access":{"mode":"password","secret":"board-key"}});
    bad["controls"][0]["expose"] = json!({"access":{"mode":"password","secret":"control-key"}});
    let plan = s
        .post("/api/v1/apply?dry_run=true")
        .session(&ada)
        .json(bad)
        .send()
        .await
        .json();
    assert_eq!(
        plan["missing_secrets"],
        json!(["board-key", "control-key", "data-key"]),
        "{plan}"
    );
    assert_eq!(plan["ok"], false);
    assert_eq!(
        plan["dashboards"][0],
        json!({"name":"loss","action":"create"})
    );
    assert_eq!(plan["controls"][0]["action"], "create");
    assert_eq!(
        plan["controls"][0]["urls"][0]["url"],
        "https://buttons-ada.example.com"
    );
    assert_eq!(
        plan["services"][0]["urls"][0]["url"],
        "https://board-ada.example.com"
    );
    assert!(s.state.store.routes().await.unwrap().is_empty());
    let r = s
        .post("/api/v1/apply")
        .session(&ada)
        .json(m.clone())
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let plan = s
        .post("/api/v1/apply?dry_run=true&replace=true")
        .session(&ada)
        .json(m)
        .send()
        .await
        .json();
    assert_eq!(plan["ok"], true, "{plan}");
    for kind in ["controls", "dashboards"] {
        assert_eq!(plan[kind][0]["action"], "replace");
    }
}

#[tokio::test]
async fn plan_predicts_port_exhaustion_without_consuming_a_port() {
    let s = Server::start_with(|c| {
        c.gateway.private_url = None;
        c.gateway.ports = Some("31000-31000".parse().unwrap());
    })
    .await;
    let ada = s.setup().await;
    let info = s.get("/api/v1/info").session(&ada).send().await.json();
    assert_eq!(info["gateway"]["ports"], "31000-31000");
    let mut m = manifest("exp");
    m["controls"] = json!([{"name":"buttons","jobs":["train"],"actions":["start"]}]);
    let plan = s
        .post("/api/v1/apply?dry_run=true")
        .session(&ada)
        .json(m.clone())
        .send()
        .await
        .json();
    assert!(
        plan["services"][0]["urls"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with(":31000")
    );
    assert_eq!(plan["controls"][0]["urls"], json!([]));
    assert!(s.state.store.gateway_ports().await.unwrap().is_empty());
    let r = s.post("/api/v1/apply").session(&ada).json(m).send().await;
    assert_eq!(r.status, 201, "{}", r.text());
    for kind in ["controls", "services"] {
        assert_eq!(plan[kind][0]["urls"], r.json()[kind][0]["urls"]);
    }
}
