//! Tests of the workload tables: the guards on every job transition, pod rows, the ledger,
//! services, routes and secrets.

use quark_model::{
    JobSpec, JobState, Priority, Resources, Role, ServiceSpec, ServiceState, job::reason,
};

use crate::testing::{at, store, t0};
use crate::users::tests::user;
use crate::*;

fn job_spec(name: &str) -> JobSpec {
    serde_json::from_value(serde_json::json!({
        "name": name, "image": "registry.example.com/team/work:1",
        "resources": {"cpu": "1", "memory": "1Gi"},
    }))
    .unwrap()
}

fn new_job(id: &str, user_id: &str, retries: u32, secs: i64) -> NewJob {
    NewJob {
        id: id.into(),
        user_id: user_id.into(),
        spec: job_spec(id),
        max_runtime: quark_model::DurationSecs(3600),
        retries,
        image: "registry.example.com/team/work:1".into(),
        cu_rate: 1.0,
        submitted_at: at(secs),
    }
}

fn pod(name: &str, workload: &str, user_id: &str, kind: PodKind) -> NewPod {
    NewPod {
        name: name.into(),
        workload_id: workload.into(),
        kind,
        user_id: user_id.into(),
        namespace: "quark-grace".into(),
        generation: 1,
        index: 0,
        node: "node-a".into(),
        resources: Resources::new(1000, 1024, 0),
        cu_rate: 1.0,
        priority: Priority::Normal,
        preemptible: false,
        admitted_at: t0(),
        deadline_at: None,
    }
}

fn ending(state: JobState, why: &str) -> Ending {
    Ending {
        state,
        reason: why.into(),
        message: String::new(),
        exit_code: None,
    }
}

#[tokio::test]
async fn job_transitions_are_guarded() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    s.insert_job(&new_job("j-a", &grace.id, 1, 0))
        .await
        .unwrap();

    // Admission: once only, and it starts the next attempt.
    let pods = [pod("j-a-1-0", "j-a", &grace.id, PodKind::Job)];
    assert!(
        s.admit_job("j-a", &["node-a".into()], 1.0, &pods, at(1))
            .await
            .unwrap()
    );
    assert!(
        !s.admit_job("j-a", &["node-a".into()], 1.0, &pods, at(2))
            .await
            .unwrap()
    );
    let j = s.job_by_id("j-a").await.unwrap().unwrap();
    assert_eq!((j.state, j.attempt), (JobState::Starting, 1));

    // A pass judging another attempt changes nothing.
    assert!(!s.mark_job_running("j-a", 2, at(3), at(3603)).await.unwrap());
    assert!(s.mark_job_running("j-a", 1, at(3), at(3603)).await.unwrap());

    // A failure spends a retry and goes back to the queue, ending the attempt's pods.
    assert!(
        s.requeue_job(
            "j-a",
            1,
            &Back {
                kind: Requeue::Retry,
                reason: reason::EXIT_CODE,
                message: "Exited 1.",
                exit_code: Some(1)
            },
            at(10)
        )
        .await
        .unwrap()
    );
    let j = s.job_by_id("j-a").await.unwrap().unwrap();
    assert_eq!((j.state, j.retries_left), (JobState::Queued, 0));
    assert!(
        s.pod_by_name("j-a-1-0")
            .await
            .unwrap()
            .unwrap()
            .ended_at
            .is_some()
    );
    // The same requeue again is stale.
    assert!(
        !s.requeue_job(
            "j-a",
            1,
            &Back {
                kind: Requeue::Retry,
                reason: reason::EXIT_CODE,
                message: "Exited 1.",
                exit_code: Some(1)
            },
            at(11)
        )
        .await
        .unwrap()
    );

    // Infrastructure loss spends the platform's retries, not the job's.
    let pods = [pod("j-a-2-0", "j-a", &grace.id, PodKind::Job)];
    assert!(
        s.admit_job("j-a", &["node-a".into()], 1.0, &pods, at(20))
            .await
            .unwrap()
    );
    assert!(
        s.requeue_job(
            "j-a",
            2,
            &Back {
                kind: Requeue::Infrastructure,
                reason: reason::NODE_LOST,
                message: "Lost.",
                exit_code: None
            },
            at(21)
        )
        .await
        .unwrap()
    );
    let j = s.job_by_id("j-a").await.unwrap().unwrap();
    assert_eq!((j.retries_left, j.infra_retries), (0, 1));

    // Finishing is guarded by the states it may come from and the attempt.
    let pods = [pod("j-a-3-0", "j-a", &grace.id, PodKind::Job)];
    assert!(
        s.admit_job("j-a", &["node-a".into()], 1.0, &pods, at(30))
            .await
            .unwrap()
    );
    let done = ending(JobState::Succeeded, "");
    assert!(
        !s.finish_job("j-a", &[JobState::Running], Some(3), &done, at(40))
            .await
            .unwrap()
    );
    assert!(
        !s.finish_job("j-a", &[JobState::Starting], Some(2), &done, at(40))
            .await
            .unwrap()
    );
    assert!(
        s.finish_job("j-a", &[JobState::Starting], Some(3), &done, at(40))
            .await
            .unwrap()
    );
    assert!(
        !s.finish_job("j-a", &[JobState::Starting], Some(3), &done, at(41))
            .await
            .unwrap()
    );
    let j = s.job_by_id("j-a").await.unwrap().unwrap();
    assert_eq!(
        (j.state, j.finished_at),
        (JobState::Succeeded, Some(at(40)))
    );
    assert!(s.unfinished_jobs().await.unwrap().is_empty());
}

#[tokio::test]
async fn cancelling_depends_on_the_state() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    s.insert_job(&new_job("j-q", &grace.id, 0, 0))
        .await
        .unwrap();
    s.insert_job(&new_job("j-r", &grace.id, 0, 1))
        .await
        .unwrap();
    let pods = [pod("j-r-1-0", "j-r", &grace.id, PodKind::Job)];
    s.admit_job("j-r", &["node-a".into()], 1.0, &pods, at(2))
        .await
        .unwrap();

    assert_eq!(
        s.cancel_job("j-q", "Cancelled.", at(3)).await.unwrap(),
        Cancel::Cancelled
    );
    assert_eq!(
        s.cancel_job("j-q", "Cancelled.", at(4)).await.unwrap(),
        Cancel::Finished
    );
    assert_eq!(
        s.cancel_job("j-r", "Cancelled.", at(3)).await.unwrap(),
        Cancel::Requested
    );
    assert!(s.job_by_id("j-r").await.unwrap().unwrap().cancel);
    assert_eq!(
        s.cancel_job("j-none", "Cancelled.", at(3)).await.unwrap(),
        Cancel::NotFound
    );
    // A cancelled active job is never requeued.
    assert!(
        !s.requeue_job(
            "j-r",
            1,
            &Back {
                kind: Requeue::Retry,
                reason: reason::EXIT_CODE,
                message: "",
                exit_code: None
            },
            at(5)
        )
        .await
        .unwrap()
    );
}

#[tokio::test]
async fn holds_priorities_and_dependencies_change_only_queued_jobs() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    s.insert_job(&new_job("j-a", &grace.id, 0, 0))
        .await
        .unwrap();
    s.insert_job(&new_job("j-b", &grace.id, 0, 1))
        .await
        .unwrap();
    let ch = JobChanges {
        priority: Some(Priority::High),
        held: Some(true),
        after: Some(vec!["j-a".into()]),
    };
    assert!(s.patch_job("j-b", &ch).await.unwrap());
    let b = s.job_by_id("j-b").await.unwrap().unwrap();
    assert!(b.held);
    assert_eq!(b.spec.priority, Priority::High);
    assert_eq!(b.spec.after, vec!["j-a".to_string()]);
    assert_eq!(
        s.queued_dependents("j-a").await.unwrap(),
        vec!["j-b".to_string()]
    );
    // The queue: the urgent first, then by submission.
    let order: Vec<String> = s
        .unfinished_jobs()
        .await
        .unwrap()
        .into_iter()
        .map(|j| j.id)
        .collect();
    assert_eq!(order, vec!["j-b".to_string(), "j-a".to_string()]);

    let pods = [pod("j-a-1-0", "j-a", &grace.id, PodKind::Job)];
    s.admit_job("j-a", &["node-a".into()], 1.0, &pods, at(2))
        .await
        .unwrap();
    assert!(
        !s.patch_job(
            "j-a",
            &JobChanges {
                held: Some(true),
                ..Default::default()
            }
        )
        .await
        .unwrap()
    );
}

/// A job of `pipeline` called `name`.
fn stage(id: &str, user_id: &str, pipeline: Option<&str>, name: &str, secs: i64) -> NewJob {
    let mut job = new_job(id, user_id, 0, secs);
    job.spec.name = name.into();
    job.spec.pipeline = pipeline.map(Into::into);
    job
}

async fn ids(jobs: Vec<JobRow>) -> Vec<String> {
    jobs.into_iter().map(|j| j.id).collect()
}

#[tokio::test]
async fn a_pipeline_is_the_newest_job_of_each_stage() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    let ada = user(&s, "ada", Role::Member).await;
    for job in [
        stage("j-prep", &grace.id, Some("exp"), "prep", 0),
        stage("j-train", &grace.id, Some("exp"), "train", 0),
        // Others that only look alike: no pipeline, another pipeline, another person.
        stage("j-loose", &grace.id, None, "train", 1),
        stage("j-other", &grace.id, Some("other"), "train", 1),
        stage("j-ada", &ada.id, Some("exp"), "train", 1),
    ] {
        s.insert_job(&job).await.unwrap();
    }
    let current = |name: &'static str| {
        let (s, id) = (s.clone(), grace.id.clone());
        async move { ids(s.current_pipeline_jobs(&id, name).await.unwrap()).await }
    };
    assert_eq!(current("exp").await, ["j-prep", "j-train"]);

    // The stage is run again under its name: the newer job is the stage.
    s.insert_job(&stage("j-train-2", &grace.id, Some("exp"), "train", 5))
        .await
        .unwrap();
    assert_eq!(current("exp").await, ["j-prep", "j-train-2"]);
    assert_eq!(current("other").await, ["j-other"]);
    assert_eq!(
        ids(s.current_pipeline_jobs(&ada.id, "exp").await.unwrap()).await,
        ["j-ada"]
    );
    // The one it replaced is still the pipeline's to cancel and delete, and is still a job.
    assert_eq!(
        ids(s.pipeline_jobs(&grace.id, "exp").await.unwrap()).await,
        ["j-prep", "j-train", "j-train-2"]
    );
    assert!(s.job_by_id("j-train").await.unwrap().is_some());

    // A new apply of the name: nothing from before is the pipeline's, also a stage the new
    // manifest does not have.
    let mut tx = s.begin().await.unwrap();
    tx.supersede_pipeline_jobs(&grace.id, "exp", at(9))
        .await
        .unwrap();
    tx.insert_job(&stage("j-prep-3", &grace.id, Some("exp"), "prep", 9))
        .await
        .unwrap();
    tx.insert_job(&stage("j-score-3", &grace.id, Some("exp"), "score", 9))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(current("exp").await, ["j-prep-3", "j-score-3"]);
    assert_eq!(current("other").await, ["j-other"]);
    assert_eq!(s.pipeline_jobs(&grace.id, "exp").await.unwrap().len(), 5);
}

/// A dashboard a manifest made for a stage shows that stage, whichever job holds it now.
#[tokio::test]
async fn a_pipeline_s_dashboard_follows_its_stage_to_the_newest_job() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    for job in [
        stage("j-prep", &grace.id, Some("exp"), "prep", 0),
        stage("j-train", &grace.id, Some("exp"), "train", 0),
        stage("j-loose", &grace.id, None, "train", 0),
    ] {
        s.insert_job(&job).await.unwrap();
    }
    let board = |id: &str, name: &str, target: serde_json::Value| -> quark_model::Dashboard {
        serde_json::from_value(serde_json::json!({
            "id": id, "owner": "grace", "builtin": false, "url": "", "embed_path": "",
            "spec": {"name": name, "target": target,
                     "charts": [{"title": "Loss", "query": "train_loss{quark_id=\"$job\"}"}]},
            "created_at": at(0), "updated_at": at(0),
        }))
        .unwrap()
    };
    for (d, pipeline) in [
        // The pipeline's own, for the train stage and for the prep stage.
        (
            board(
                "d-train",
                "train",
                serde_json::json!({"job": "j-train", "pipeline": "exp"}),
            ),
            Some("exp"),
        ),
        (
            board("d-prep", "prep", serde_json::json!({"job": "j-prep"})),
            Some("exp"),
        ),
        // Made by hand for the same job, and one for a job outside the pipeline.
        (
            board("d-hand", "hand", serde_json::json!({"job": "j-train"})),
            None,
        ),
        (
            board("d-loose", "loose", serde_json::json!({"job": "j-loose"})),
            None,
        ),
    ] {
        s.insert_dashboard(&grace.id, &d, pipeline).await.unwrap();
    }
    let targets = || {
        let (s, id) = (s.clone(), grace.id.clone());
        async move {
            let mut out: Vec<(String, Option<String>)> = s
                .dashboards(&id, None)
                .await
                .unwrap()
                .into_iter()
                .map(|d| (d.id, d.spec.target.job))
                .collect();
            out.sort();
            out
        }
    };
    let on = |pairs: [(&str, &str); 4]| -> Vec<(String, Option<String>)> {
        pairs
            .into_iter()
            .map(|(d, j)| (d.to_owned(), Some(j.to_owned())))
            .collect()
    };

    // The stage is run again (a retry, or the control page's start).
    s.insert_job(&stage("j-train-2", &grace.id, Some("exp"), "train", 5))
        .await
        .unwrap();
    assert_eq!(
        targets().await,
        on([
            ("d-hand", "j-train"),
            ("d-loose", "j-loose"),
            ("d-prep", "j-prep"),
            ("d-train", "j-train-2"),
        ])
    );
    let d = s.dashboard(&grace.id, "d-train").await.unwrap().unwrap();
    assert_eq!(d.spec.target.pipeline.as_deref(), Some("exp"));
    assert_eq!(d.spec.charts.len(), 1);
    assert_eq!(d.updated_at, at(5));
    assert_eq!(d.created_at, at(0));

    // And again, and a job of the same name outside the pipeline moves nothing.
    s.insert_job(&stage("j-train-3", &grace.id, Some("exp"), "train", 7))
        .await
        .unwrap();
    s.insert_job(&stage("j-loose-2", &grace.id, None, "train", 8))
        .await
        .unwrap();
    s.insert_job(&stage("j-prep-2", &grace.id, Some("exp"), "prep", 9))
        .await
        .unwrap();
    assert_eq!(
        targets().await,
        on([
            ("d-hand", "j-train"),
            ("d-loose", "j-loose"),
            ("d-prep", "j-prep-2"),
            ("d-train", "j-train-3"),
        ])
    );
}

/// A control's buttons are for what its jobs are doing now: a job that is run again is a new job,
/// and the control looks after that one.
#[tokio::test]
async fn a_control_follows_its_jobs_when_they_are_run_again() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    let ada = user(&s, "ada", Role::Member).await;
    let linus = user(&s, "linus", Role::Admin).await;
    for job in [
        stage("j-prep", &grace.id, Some("exp"), "prep", 0),
        stage("j-train", &grace.id, Some("exp"), "train", 0),
        stage("j-loose", &grace.id, None, "train", 0),
        // Another person's stage of the same pipeline name and stage name.
        stage("j-ada", &ada.id, Some("exp"), "train", 0),
    ] {
        s.insert_job(&job).await.unwrap();
    }
    let control = |id: &str, user_id: &str, pipeline: Option<&str>, jobs: &[&str]| NewControl {
        id: id.into(),
        user_id: user_id.into(),
        spec: serde_json::from_value(serde_json::json!({
            "name": id, "title": "Panel", "jobs": jobs, "services": ["s-aaaaaaaaaa"],
            "actions": ["stop", "start"],
        }))
        .unwrap(),
        pipeline: pipeline.map(Into::into),
        expires_at: None,
        created_at: at(1),
    };
    for c in [
        // The pipeline's own, one made by hand, an admin's over grace's job, and ada's.
        control("c-pipe", &grace.id, Some("exp"), &["j-prep", "j-train"]),
        control("c-hand", &grace.id, None, &["j-train", "j-loose"]),
        control("c-admin", &linus.id, None, &["j-train"]),
        control("c-ada", &ada.id, None, &["j-ada"]),
    ] {
        s.insert_control(&c).await.unwrap();
    }
    let jobs_of = |id: &'static str| {
        let s = s.clone();
        async move { s.control(id).await.unwrap().unwrap().spec.jobs }
    };

    // The stage is run again: every control that looked after it looks after the new job, in the
    // old one's place, whoever made the control.
    s.insert_job(&stage("j-train-2", &grace.id, Some("exp"), "train", 5))
        .await
        .unwrap();
    assert_eq!(jobs_of("c-pipe").await, ["j-prep", "j-train-2"]);
    assert_eq!(jobs_of("c-hand").await, ["j-train-2", "j-loose"]);
    assert_eq!(jobs_of("c-admin").await, ["j-train-2"]);
    assert_eq!(jobs_of("c-ada").await, ["j-ada"]);
    // Nothing else about a control moves.
    let c = s.control("c-pipe").await.unwrap().unwrap();
    assert_eq!(c.spec.services, ["s-aaaaaaaaaa"]);
    assert_eq!(c.spec.title.as_deref(), Some("Panel"));
    assert_eq!(c.spec.actions.len(), 2);
    assert_eq!(c.pipeline.as_deref(), Some("exp"));

    // A job outside a pipeline has no stage to be found by, so the retry names the two jobs.
    assert_eq!(
        s.controls_follow_job("j-loose", "j-loose-2").await.unwrap(),
        1
    );
    assert_eq!(jobs_of("c-hand").await, ["j-train-2", "j-loose-2"]);
    assert_eq!(s.controls_follow_job("j-nobody", "j-x").await.unwrap(), 0);
    assert_eq!(jobs_of("c-hand").await, ["j-train-2", "j-loose-2"]);

    // A job of the same name outside the pipeline, or in somebody else's, moves nothing.
    s.insert_job(&stage("j-loose-3", &grace.id, None, "train", 6))
        .await
        .unwrap();
    s.insert_job(&stage("j-ada-other", &ada.id, Some("other"), "train", 6))
        .await
        .unwrap();
    assert_eq!(jobs_of("c-pipe").await, ["j-prep", "j-train-2"]);
    assert_eq!(jobs_of("c-ada").await, ["j-ada"]);

    // A control that names two runs of one stage ends with the stage once, where it first stood.
    s.insert_control(&control(
        "c-both",
        &grace.id,
        None,
        &["j-train", "j-prep", "j-train-2"],
    ))
    .await
    .unwrap();
    s.insert_job(&stage("j-train-3", &grace.id, Some("exp"), "train", 7))
        .await
        .unwrap();
    assert_eq!(jobs_of("c-both").await, ["j-train-3", "j-prep"]);
    assert_eq!(jobs_of("c-pipe").await, ["j-prep", "j-train-3"]);
    assert_eq!(jobs_of("c-admin").await, ["j-train-3"]);
}

#[tokio::test]
async fn the_queue_is_one_indexed_query() {
    let s = store().await;
    let mut c = s.reader().await.unwrap();
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "EXPLAIN QUERY PLAN SELECT id FROM jobs WHERE state IN ('queued', 'starting', 'running')",
    )
    .fetch_all(&mut *c)
    .await
    .unwrap();
    let text: Vec<&str> = plan.iter().map(|p| p.3.as_str()).collect();
    assert!(
        text.iter().any(|t| t.contains("jobs_unfinished")),
        "{text:?}"
    );
}

#[tokio::test]
async fn pod_rows_end_once_and_are_forgotten_only_when_ended() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    s.insert_pods(&[pod("s-a-1-0", "s-a", &grace.id, PodKind::Service)])
        .await
        .unwrap();
    s.observe_pod("s-a-1-0", "uid-1", true).await.unwrap();
    let p = s.pod_by_name("s-a-1-0").await.unwrap().unwrap();
    assert_eq!(
        (p.uid.as_deref(), p.ready, p.owner.as_str()),
        (Some("uid-1"), true, "grace")
    );

    s.forget_pod("s-a-1-0").await.unwrap();
    assert!(
        s.pod_by_name("s-a-1-0").await.unwrap().is_some(),
        "a live row is not forgotten"
    );
    assert!(s.end_pod("s-a-1-0", at(5)).await.unwrap());
    assert!(!s.end_pod("s-a-1-0", at(6)).await.unwrap());
    assert_eq!(
        s.pod_by_name("s-a-1-0").await.unwrap().unwrap().ended_at,
        Some(at(5))
    );
    s.forget_pod("s-a-1-0").await.unwrap();
    assert!(s.pod_by_name("s-a-1-0").await.unwrap().is_none());

    // Waiting is recorded from the first time it is seen, and cleared.
    s.insert_pods(&[pod("j-b-1-0", "j-b", &grace.id, PodKind::Job)])
        .await
        .unwrap();
    s.pod_waiting("j-b-1-0", Some(at(10))).await.unwrap();
    s.pod_waiting("j-b-1-0", Some(at(20))).await.unwrap();
    assert_eq!(
        s.pod_by_name("j-b-1-0")
            .await
            .unwrap()
            .unwrap()
            .waiting_since,
        Some(at(10))
    );
    s.pod_waiting("j-b-1-0", None).await.unwrap();
    assert_eq!(
        s.pod_by_name("j-b-1-0")
            .await
            .unwrap()
            .unwrap()
            .waiting_since,
        None
    );
}

fn interval(uid: &str, user_id: &str, start: i64, seen: i64) -> NewInterval {
    NewInterval {
        pod_uid: uid.into(),
        user_id: user_id.into(),
        kind: PodKind::Job,
        workload_id: "j-a".into(),
        node: "node-a".into(),
        resources: Resources::new(1000, 1024, 0),
        cu_rate: 2.0,
        started_at: at(start),
        ended_at: None,
        seen_at: at(seen),
    }
}

#[tokio::test]
async fn ledger_intervals_open_once_and_close_where_they_were_last_seen() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    assert!(
        s.open_interval(&interval("uid-1", &grace.id, 100, 100))
            .await
            .unwrap()
    );
    // Opening again (a restarted controller) keeps the first.
    assert!(
        !s.open_interval(&interval("uid-1", &grace.id, 150, 150))
            .await
            .unwrap()
    );
    s.heartbeat_intervals(&["uid-1".into()], at(400))
        .await
        .unwrap();
    let open = s.open_intervals().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(
        (open[0].started_at, open[0].last_seen_at, open[0].cu_rate),
        (at(100), at(400), 2.0)
    );

    // The pod vanished while nobody watched: it is charged to its last heartbeat.
    assert!(s.close_interval_at_last_seen("uid-1").await.unwrap());
    let i = &s.workload_intervals("j-a").await.unwrap()[0];
    assert_eq!(i.ended_at, Some(at(400)));
    assert!(
        !s.close_interval("uid-1", at(900)).await.unwrap(),
        "a closed interval stays closed"
    );

    // An end before the start is clamped to the start.
    s.open_interval(&interval("uid-2", &grace.id, 500, 500))
        .await
        .unwrap();
    assert!(s.close_interval("uid-2", at(450)).await.unwrap());
    let i = s
        .workload_intervals("j-a")
        .await
        .unwrap()
        .into_iter()
        .find(|i| i.pod_uid == "uid-2")
        .unwrap();
    assert_eq!(i.ended_at, Some(at(500)));
    assert_eq!(
        s.intervals_overlapping(at(0), at(1000))
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(
        s.intervals_overlapping(at(600), at(1000))
            .await
            .unwrap()
            .is_empty()
    );
}

fn service_spec(name: &str) -> ServiceSpec {
    serde_json::from_value(serde_json::json!({
        "name": name, "image": "registry.example.com/team/web:1", "port": 8080,
        "resources": {"cpu": "1", "memory": "1Gi"},
    }))
    .unwrap()
}

#[tokio::test]
async fn service_state_changes_only_when_something_changed() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    s.insert_service(&NewService {
        id: "s-a".into(),
        user_id: grace.id.clone(),
        spec: service_spec("web"),
        image: "registry.example.com/team/web:1".into(),
        cu_rate: 1.0,
        created_at: t0(),
        expires_at: Some(at(3600)),
    })
    .await
    .unwrap();
    let row = s.service_by_id("s-a").await.unwrap().unwrap();
    assert_eq!((row.state, row.started_at), (ServiceState::Deploying, None));

    assert!(
        s.set_service_state("s-a", ServiceState::Running, "", "", 1, at(10))
            .await
            .unwrap()
    );
    assert!(
        !s.set_service_state("s-a", ServiceState::Running, "", "", 1, at(20))
            .await
            .unwrap()
    );
    let row = s.service_by_id("s-a").await.unwrap().unwrap();
    assert_eq!(
        (
            row.state,
            row.ready_replicas,
            row.started_at,
            row.updated_at
        ),
        (ServiceState::Running, 1, Some(at(10)), at(10))
    );

    assert!(
        s.set_service_desired("s-a", Desired::Stopped, false, at(30))
            .await
            .unwrap()
    );
    assert!(
        s.set_service_state(
            "s-a",
            ServiceState::Stopped,
            "stopped",
            "Stopped.",
            0,
            at(30)
        )
        .await
        .unwrap()
    );
    let row = s.service_by_id("s-a").await.unwrap().unwrap();
    assert_eq!(
        (row.desired, row.stopped_at, row.started_at),
        (Desired::Stopped, Some(at(30)), None)
    );
    assert!(
        s.set_service_desired("s-a", Desired::Running, true, at(40))
            .await
            .unwrap()
    );
    assert_eq!(s.service_by_id("s-a").await.unwrap().unwrap().generation, 2);

    assert!(s.delete_service("s-a", at(50)).await.unwrap());
    assert!(!s.delete_service("s-a", at(60)).await.unwrap());
    assert!(
        !s.set_service_state("s-a", ServiceState::Running, "", "", 1, at(70))
            .await
            .unwrap()
    );
    assert!(s.service_by_name(&grace.id, "web").await.unwrap().is_none());
}

#[tokio::test]
async fn a_hostname_is_held_by_one_target() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    let route = |host: &str, target: &str| RouteRow {
        hostname: host.into(),
        kind: "service".into(),
        target_id: target.into(),
        user_id: grace.id.clone(),
        public: true,
        integration_id: None,
        dns_record_id: None,
        created_at: t0(),
    };
    s.insert_route(&route("web.example.com", "s-a"))
        .await
        .unwrap();
    let err = s
        .insert_route(&route("WEB.example.com", "s-b"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Conflict { .. }), "{err:?}");
    assert_eq!(s.routes_of("s-a").await.unwrap().len(), 1);
    assert_eq!(s.delete_routes("s-a").await.unwrap(), 1);
    s.insert_route(&route("web.example.com", "s-b"))
        .await
        .unwrap();
}

#[tokio::test]
async fn secrets_are_replaced_by_name() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    s.put_secret(&grace.id, "token", b"sealed-1", at(0))
        .await
        .unwrap();
    s.put_secret(&grace.id, "token", b"sealed-2", at(10))
        .await
        .unwrap();
    let list = s.secrets_of(&grace.id).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].created_at, list[0].updated_at), (at(0), at(10)));
    assert_eq!(
        s.sealed_secret(&grace.id, "token")
            .await
            .unwrap()
            .as_deref(),
        Some(&b"sealed-2"[..])
    );
}

#[tokio::test]
async fn volumes_are_unique_per_user_and_bind_to_a_node() {
    let s = store().await;
    let grace = user(&s, "grace", Role::Member).await;
    let linus = user(&s, "linus", Role::Member).await;
    let size = quark_model::Memory(10 * 1024);
    assert!(
        s.create_volume("v-a", &grace.id, "data", size, t0())
            .await
            .unwrap()
    );
    assert!(
        !s.create_volume("v-b", &grace.id, "data", size, t0())
            .await
            .unwrap()
    );
    assert!(
        s.create_volume("v-c", &linus.id, "data", size, t0())
            .await
            .unwrap()
    );
    s.bind_volume(&grace.id, "data", "node-a").await.unwrap();
    assert_eq!(
        s.volume(&grace.id, "data")
            .await
            .unwrap()
            .unwrap()
            .node
            .as_deref(),
        Some("node-a")
    );
    assert_eq!(s.volumes(None).await.unwrap().len(), 2);
    assert!(s.delete_volume(&grace.id, "data").await.unwrap());
    assert!(!s.delete_volume(&grace.id, "data").await.unwrap());
}
