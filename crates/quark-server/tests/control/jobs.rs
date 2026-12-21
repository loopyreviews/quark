//! The scheduler and jobs controllers: every way a job can end, retries, node loss, cancel races,
//! dependencies, holds and priorities.

use super::*;
use quark_kube::{ClusterError, Operation};
use quark_model::job::reason;
use quark_server::audit::Actor;
use quark_server::control::jobs::{INFRA_RETRIES, STUCK_AFTER};
use quark_server::work::ops;
use quark_store::JobChanges;

fn spec(name: &str) -> Value {
    job(name, "1", "1Gi", &["train"])
}

fn with(mut v: Value, extra: Value) -> Value {
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

#[tokio::test(start_paused = true)]
async fn a_job_runs_and_succeeds_and_its_log_is_kept() {
    let env = Env::new().await;
    let j = env.submit("grace", spec("train")).await;
    assert_eq!(env.job(&j.id).await.state, JobState::Queued);

    env.scheduler().await;
    let row = env.job(&j.id).await;
    assert_eq!(row.state, JobState::Starting);
    assert_eq!(row.placement, vec!["node-a".to_string()]);
    let pods = env.pods(&j.id).await;
    assert_eq!(pods, vec![format!("{}-1-0", j.id)]);

    env.run_pods("grace", &j.id).await;
    env.jobs().await;
    let row = env.job(&j.id).await;
    assert_eq!(row.state, JobState::Running);
    assert!(row.started_at.is_some() && row.deadline_at.is_some());

    env.cluster
        .log(&Env::ns("grace"), &pods[0], "epoch 1\n")
        .unwrap();
    env.advance(90).await;
    env.finish_pods("grace", &j.id, 0).await;
    env.settle().await;
    let row = env.job(&j.id).await;
    assert_eq!(row.state, JobState::Succeeded, "{row:?}");
    assert_eq!(row.exit_code, Some(0));
    // The pod is gone, its log archived, and its run settled into the job's units.
    assert!(env.pods(&j.id).await.is_empty());
    let log = env
        .state
        .config
        .data_dir
        .join("logs")
        .join(&j.id)
        .join(format!("{}.log", pods[0]));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("epoch 1"), "{text}");
    let row = env.job(&j.id).await;
    assert!(row.cu_settled);
    assert!(row.cu_used > 0.0);
    let events = env.events(&j.id).await;
    assert!(
        events.contains(&"running".to_string()) && events.contains(&"succeeded".to_string()),
        "{events:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_failing_job_retries_then_fails_with_its_exit_code() {
    let env = Env::new().await;
    let j = env
        .submit("grace", with(spec("flaky"), json!({"retries": 1})))
        .await;
    env.start("grace", &j.id).await;
    env.finish_pods("grace", &j.id, 3).await;
    env.jobs().await;
    let row = env.job(&j.id).await;
    assert_eq!(row.state, JobState::Queued, "{row:?}");
    assert_eq!(
        row.attempt, 1,
        "the next attempt is counted when it is admitted"
    );
    assert_eq!(row.retries_left, 0);

    env.start("grace", &j.id).await;
    assert_eq!(env.pods(&j.id).await, vec![format!("{}-2-0", j.id)]);
    env.finish_pods("grace", &j.id, 3).await;
    env.settle().await;
    let row = env.job(&j.id).await;
    assert_eq!(row.state, JobState::Failed);
    assert_eq!(row.reason, reason::EXIT_CODE);
    assert_eq!(row.exit_code, Some(3));
    assert!(env.pods(&j.id).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_memory_kill_is_out_of_memory() {
    let env = Env::new().await;
    let j = env.submit("grace", spec("big")).await;
    env.start("grace", &j.id).await;
    env.cluster
        .oom_kill(&Env::ns("grace"), &format!("{}-1-0", j.id))
        .unwrap();
    env.jobs().await;
    let row = env.job(&j.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Failed, reason::OUT_OF_MEMORY)
    );
}

#[tokio::test(start_paused = true)]
async fn an_image_that_never_pulls_fails_after_the_wait() {
    let env = Env::new().await;
    let j = env.submit("grace", spec("typo")).await;
    env.scheduler().await;
    env.cluster
        .fail_pull(&Env::ns("grace"), &format!("{}-1-0", j.id))
        .unwrap();
    env.jobs().await;
    assert_eq!(env.job(&j.id).await.state, JobState::Starting);
    env.advance(STUCK_AFTER.as_secs() - 10).await;
    env.jobs().await;
    assert_eq!(env.job(&j.id).await.state, JobState::Starting);
    env.advance(20).await;
    env.jobs().await;
    let row = env.job(&j.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Failed, reason::IMAGE_PULL),
        "{row:?}"
    );
    env.jobs().await;
    assert!(env.pods(&j.id).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_pod_no_node_will_take_fails_as_unschedulable() {
    let env = Env::new().await;
    let j = env.submit("grace", spec("nowhere")).await;
    // The store still believes in node-a, but the cluster has cordoned it.
    let mut cordoned = node("node-a", 8000, 16384);
    cordoned.cordoned = true;
    env.cluster.add_node(cordoned);
    env.scheduler().await;
    env.jobs().await;
    assert_eq!(env.job(&j.id).await.state, JobState::Starting);
    env.advance(STUCK_AFTER.as_secs() + 1).await;
    env.jobs().await;
    let row = env.job(&j.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Failed, reason::UNSCHEDULABLE),
        "{row:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn one_failing_worker_stops_the_others() {
    let env = Env::new().await;
    let j = env
        .submit("grace", with(spec("ddp"), json!({"workers": 3})))
        .await;
    env.start("grace", &j.id).await;
    let pods = env.pods(&j.id).await;
    assert_eq!(pods.len(), 3);
    // Several workers meet at a rendezvous address: a headless service of the job's id.
    assert!(env.cluster.endpoints(&Env::ns("grace"), &j.id).is_ok());
    env.cluster.finish(&Env::ns("grace"), &pods[1], 1).unwrap();
    env.jobs().await;
    let row = env.job(&j.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Failed, reason::EXIT_CODE)
    );
    assert_eq!(row.exit_code, Some(1));
    env.settle().await;
    assert!(
        env.pods(&j.id).await.is_empty(),
        "the other workers are stopped"
    );
    assert!(
        env.cluster.endpoints(&Env::ns("grace"), &j.id).is_err(),
        "the rendezvous service is removed"
    );
}

#[tokio::test(start_paused = true)]
async fn a_job_past_its_runtime_times_out() {
    let env = Env::new().await;
    let j = env
        .submit("grace", with(spec("slow"), json!({"max_runtime": "2m"})))
        .await;
    env.start("grace", &j.id).await;
    env.advance(119).await;
    env.jobs().await;
    assert_eq!(env.job(&j.id).await.state, JobState::Running);
    env.advance(2).await;
    env.jobs().await;
    let row = env.job(&j.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::TimedOut, reason::DEADLINE)
    );
    env.jobs().await;
    assert!(env.pods(&j.id).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn cancelling_queued_and_running_jobs() {
    let env = Env::new().await;
    let queued = env.submit("grace", spec("later")).await;
    let row = ops::cancel_job(&env.state, &Actor::system(), &env.job(&queued.id).await)
        .await
        .unwrap();
    assert_eq!(row.state, JobState::Cancelled);

    let running = env.submit("grace", spec("now")).await;
    env.start("grace", &running.id).await;
    ops::cancel_job(&env.state, &Actor::system(), &env.job(&running.id).await)
        .await
        .unwrap();
    env.jobs().await;
    let row = env.job(&running.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Cancelled, reason::CANCELLED)
    );
    assert!(env.pods(&running.id).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_cancel_that_arrives_after_success_keeps_the_success() {
    let env = Env::new().await;
    let j = env
        .submit("grace", with(spec("race"), json!({"workers": 2})))
        .await;
    env.start("grace", &j.id).await;
    env.finish_pods("grace", &j.id, 0).await;
    // The cancel lands before the controller has seen the workers finish.
    ops::cancel_job(&env.state, &Actor::system(), &env.job(&j.id).await)
        .await
        .unwrap();
    env.jobs().await;
    assert_eq!(env.job(&j.id).await.state, JobState::Succeeded);
}

#[tokio::test(start_paused = true)]
async fn a_lost_node_requeues_without_spending_a_retry_until_the_cap() {
    let env = Env::new().await;
    let j = env
        .submit("grace", with(spec("fragile"), json!({"retries": 2})))
        .await;
    for round in 1..=INFRA_RETRIES + 1 {
        env.start("grace", &j.id).await;
        env.cluster.kill_node("node-a");
        control::nodes::pass(&env.state).await.unwrap();
        env.jobs().await;
        let row = env.job(&j.id).await;
        if round <= INFRA_RETRIES {
            assert_eq!(
                (row.state, row.reason.as_str()),
                (JobState::Queued, reason::NODE_LOST),
                "round {round}"
            );
            assert_eq!(row.retries_left, 2, "node loss does not spend a retry");
            env.cluster.add_node(node("node-a", 8000, 16384));
            control::nodes::pass(&env.state).await.unwrap();
        } else {
            assert_eq!(
                (row.state, row.reason.as_str()),
                (JobState::Failed, reason::CLUSTER_ERROR),
                "{row:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_job_fails_the_rest_of_its_chain() {
    let env = Env::new().await;
    let a = env.submit("grace", spec("a")).await;
    let b = env
        .submit("grace", with(spec("b"), json!({"after": ["a"]})))
        .await;
    let c = env
        .submit("grace", with(spec("c"), json!({"after": ["b"]})))
        .await;
    env.start("grace", &a.id).await;
    let row = env.job(&b.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Queued, reason::DEPENDENCY)
    );
    env.finish_pods("grace", &a.id, 2).await;
    env.settle_n(3).await;
    for id in [&b.id, &c.id] {
        let row = env.job(id).await;
        assert_eq!(
            (row.state, row.reason.as_str()),
            (JobState::Failed, reason::DEPENDENCY_FAILED),
            "{row:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_chain_runs_in_order() {
    let env = Env::new().await;
    let a = env.submit("grace", spec("a")).await;
    let b = env
        .submit("grace", with(spec("b"), json!({"after": ["a"]})))
        .await;
    env.start("grace", &a.id).await;
    env.finish_pods("grace", &a.id, 0).await;
    env.settle().await;
    assert_eq!(env.job(&a.id).await.state, JobState::Succeeded);
    env.start("grace", &b.id).await;
}

#[tokio::test(start_paused = true)]
async fn a_held_job_waits_until_released() {
    let env = Env::new().await;
    let j = env.submit("grace", spec("held")).await;
    let hold = JobChanges {
        held: Some(true),
        ..Default::default()
    };
    assert!(env.state.store.patch_job(&j.id, &hold).await.unwrap());
    env.scheduler().await;
    let row = env.job(&j.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Queued, reason::HELD)
    );
    let release = JobChanges {
        held: Some(false),
        ..Default::default()
    };
    env.state.store.patch_job(&j.id, &release).await.unwrap();
    env.start("grace", &j.id).await;
}

#[tokio::test(start_paused = true)]
async fn raising_a_priority_moves_a_job_ahead() {
    let env = Env::new().await;
    let big = env
        .submit("grace", job("big", "8", "1Gi", &["train"]))
        .await;
    env.start("grace", &big.id).await;
    let first = env
        .submit("linus", job("first", "8", "1Gi", &["train"]))
        .await;
    let second = env
        .submit("linus", job("second", "8", "1Gi", &["train"]))
        .await;
    env.scheduler().await;
    assert_eq!(env.job(&first.id).await.reason, reason::CAPACITY);
    let up = JobChanges {
        priority: Some(quark_model::Priority::High),
        ..Default::default()
    };
    env.state.store.patch_job(&second.id, &up).await.unwrap();
    env.finish_pods("grace", &big.id, 0).await;
    env.settle().await;
    env.scheduler().await;
    assert_eq!(env.job(&second.id).await.state, JobState::Starting);
    assert_eq!(env.job(&first.id).await.state, JobState::Queued);
}

#[tokio::test(start_paused = true)]
async fn a_failing_cluster_api_is_retried_on_the_next_pass() {
    let env = Env::new().await;
    let j = env.submit("grace", spec("patient")).await;
    env.cluster.fail_next(
        Operation::CreatePod,
        ClusterError::Unavailable("down".into()),
    );
    let _ = control::scheduler::pass(&env.state).await;
    // Admitted, but its pod was never made: the next pass makes it.
    assert_eq!(env.job(&j.id).await.state, JobState::Starting);
    assert!(env.pods(&j.id).await.is_empty());
    env.cluster.fail_next(
        Operation::ListPods,
        ClusterError::Unavailable("down".into()),
    );
    assert!(control::jobs::pass(&env.state).await.is_err());
    env.scheduler().await;
    assert_eq!(env.pods(&j.id).await.len(), 1);
    env.run_pods("grace", &j.id).await;
    env.jobs().await;
    assert_eq!(env.job(&j.id).await.state, JobState::Running);
}

#[tokio::test(start_paused = true)]
async fn a_restart_mid_start_makes_the_missing_pods() {
    let mut env = Env::new().await;
    let j = env
        .submit("grace", with(spec("ddp"), json!({"workers": 2})))
        .await;
    // The first pod is made, then the server dies before the second.
    env.cluster.fail_next(
        Operation::CreatePod,
        ClusterError::Unavailable("down".into()),
    );
    let _ = control::scheduler::pass(&env.state).await;
    env.restart().await;
    env.scheduler().await;
    env.scheduler().await;
    assert_eq!(env.pods(&j.id).await.len(), 2);
    let starting = env
        .events(&j.id)
        .await
        .iter()
        .filter(|e| *e == "starting")
        .count();
    assert_eq!(starting, 1, "one event however many passes it takes");
    env.run_pods("grace", &j.id).await;
    env.jobs().await;
    assert_eq!(env.job(&j.id).await.state, JobState::Running);
}

#[tokio::test(start_paused = true)]
async fn a_restart_mid_finish_still_records_the_ending() {
    let mut env = Env::new().await;
    let j = env.submit("grace", spec("done")).await;
    env.start("grace", &j.id).await;
    env.advance(30).await;
    env.finish_pods("grace", &j.id, 0).await;
    env.restart().await;
    env.settle().await;
    let row = env.job(&j.id).await;
    assert_eq!(row.state, JobState::Succeeded);
    assert!(row.cu_settled);
    assert!(env.pods(&j.id).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_exhausted_quota_waits_for_the_window_to_roll_over() {
    let env = Env::new().await;
    let hour = with(spec("first"), json!({"max_runtime": "1h"}));
    let rate = env.submit("ada", hour.clone()).await.cu.rate.0;
    // Room for one hour-long run a week and a half, not two.
    env.set_policy("grace", json!({"cu_weekly": rate * 1.5}))
        .await;
    let first = env.submit("grace", hour.clone()).await;
    env.start("grace", &first.id).await;
    env.advance(3590).await;
    env.finish_pods("grace", &first.id, 0).await;
    env.settle().await;
    assert_eq!(env.job(&first.id).await.state, JobState::Succeeded);

    let second = env
        .submit("grace", with(hour.clone(), json!({"name": "second"})))
        .await;
    env.scheduler().await;
    let row = env.job(&second.id).await;
    assert_eq!(
        (row.state, row.reason.as_str()),
        (JobState::Queued, reason::QUOTA),
        "{row:?}"
    );
    // Linus is not held back by grace's quota.
    let other = env
        .submit("linus", with(hour, json!({"name": "other"})))
        .await;
    env.start("linus", &other.id).await;
    env.advance(7 * 24 * 3600).await;
    env.scheduler().await;
    assert_eq!(env.job(&second.id).await.state, JobState::Starting);
}
