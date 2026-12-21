//! Accounting, end to end: a busy afternoon on two nodes, simulated minute by minute. Every
//! job's units must match its pods' running time to the second, no user may pass a limit, and no
//! node may hold more than its allocatable resources less the reserve, at any moment.

use std::collections::BTreeMap;

use super::*;
use quark_model::{Resources, ServiceState};

const TICK: u64 = 60;

struct Tracked {
    owner: &'static str,
    /// How long its workers run before they exit 0.
    seconds: i64,
    /// When the test marked its pods running, and when it ended them.
    ran: Option<(DateTime<Utc>, Option<DateTime<Utc>>)>,
}

#[tokio::test(start_paused = true)]
async fn units_match_running_time_and_no_limit_is_passed() {
    let env = Env::with_nodes(&[node("node-a", 4000, 8192), node("node-b", 4000, 8192)]).await;
    let reserve = Resources::new(500, 512, 0);
    let mut settings = (*env.state.settings()).clone();
    settings.defaults.node_reserve = reserve;
    env.state
        .store
        .put_settings(&settings, env.now())
        .await
        .unwrap();
    env.state.set_settings(settings);

    let one_core = job("probe", "1", "1Gi", &["train"]);
    let mut probe = one_core.clone();
    probe["max_runtime"] = json!("2h");
    let rate = env.submit("ada", probe.clone()).await.cu.rate.0;
    let cancel = env
        .job(
            &env.state
                .store
                .list_jobs(&Default::default())
                .await
                .unwrap()[0]
                .id,
        )
        .await;
    quark_server::work::ops::cancel_job(&env.state, &quark_server::audit::Actor::system(), &cancel)
        .await
        .unwrap();
    // Grace may use three and a half core-hours a week; her jobs could ask for more.
    let limit = rate * 3.5;
    env.set_policy("grace", json!({"cu_weekly": limit})).await;

    let mut tracked: BTreeMap<String, Tracked> = BTreeMap::new();
    for (i, minutes) in [10, 20, 30, 15, 50, 5].into_iter().enumerate() {
        let mut spec = probe.clone();
        spec["name"] = json!(format!("g{i}"));
        let j = env.submit("grace", spec).await;
        tracked.insert(
            j.id,
            Tracked {
                owner: "grace",
                seconds: minutes * 60,
                ran: None,
            },
        );
    }
    for (i, minutes) in [25, 40, 10].into_iter().enumerate() {
        let spec = json!({
            "name": format!("l{i}"), "image": "registry.example.com/team/work:1",
            "resources": {"cpu": "1500m", "memory": "2Gi"}, "workers": 2, "max_runtime": "1h",
        });
        let j = env.submit("linus", spec).await;
        tracked.insert(
            j.id,
            Tracked {
                owner: "linus",
                seconds: minutes * 60,
                ran: None,
            },
        );
    }
    let svc = env
        .create_service(
            "linus",
            json!({
                "name": "board", "image": "registry.example.com/team/web:1", "port": 8080,
                "resources": {"cpu": "500m", "memory": "512Mi"}, "ttl": "1h",
            }),
        )
        .await;
    let mut svc_ran: Option<DateTime<Utc>> = None;
    let mut svc_stopped: Option<DateTime<Utc>> = None;

    let nodes: BTreeMap<String, Resources> = env
        .state
        .store
        .nodes()
        .await
        .unwrap()
        .into_iter()
        .map(|n| (n.name, n.allocatable))
        .collect();

    for _ in 0..400 {
        env.settle().await;

        // What the cluster's workers do this minute.
        for (id, t) in tracked.iter_mut() {
            let row = env.job(id).await;
            match (row.state, t.ran) {
                (JobState::Starting, None) => {
                    env.run_pods(t.owner, id).await;
                    t.ran = Some((env.now(), None));
                }
                (JobState::Running, Some((from, None)))
                    if (env.now() - from).num_seconds() >= t.seconds =>
                {
                    env.finish_pods(t.owner, id, 0).await;
                    t.ran = Some((from, Some(env.now())));
                }
                _ => {}
            }
        }
        let s = env.service(&svc.id).await;
        if svc_ran.is_none() && !env.pods(&svc.id).await.is_empty() {
            env.run_pods("linus", &svc.id).await;
            svc_ran = Some(env.now());
        }
        if s.state == ServiceState::Expired && svc_stopped.is_none() {
            svc_stopped = Some(s.updated_at);
        }

        // No node over what it may give, no user over their limit.
        let mut held: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for p in env
            .state
            .store
            .all_pods()
            .await
            .unwrap()
            .iter()
            .filter(|p| p.ended_at.is_none())
        {
            let h = held.entry(p.node.clone()).or_default();
            h.0 += u64::from(p.resources.cpu.0);
            h.1 += p.resources.memory.0;
        }
        for (n, (cpu, mem)) in &held {
            let a = nodes[n];
            assert!(
                *cpu <= u64::from(a.cpu.0 - reserve.cpu.0),
                "{n} holds {cpu}m"
            );
            assert!(*mem <= a.memory.0 - reserve.memory.0, "{n} holds {mem}Mi");
        }
        let grace = env.user("grace").await;
        let usage = quark_server::usage::summary(&env.state, &grace, &env.state.policy_of(&grace))
            .await
            .unwrap();
        assert!(
            usage.week.used.0 <= limit + 1e-9,
            "grace used {} of {limit}",
            usage.week.used.0
        );

        let settled = {
            let mut all = true;
            for id in tracked.keys() {
                let row = env.job(id).await;
                all &= row.state.is_terminal() && row.cu_settled
                    || row.state == JobState::Queued
                        && row.reason == quark_model::job::reason::QUOTA;
            }
            all
        };
        if settled && svc_stopped.is_some() && env.pods(&svc.id).await.is_empty() {
            break;
        }
        env.advance(TICK).await;
    }

    // Every job ran, or waits for grace's quota, and was charged its running time exactly.
    let mut grace_total = 0.0;
    let mut waiting = 0;
    for (id, t) in &tracked {
        let row = env.job(id).await;
        let Some((from, Some(to))) = t.ran else {
            assert_eq!(row.state, JobState::Queued, "{row:?}");
            waiting += 1;
            continue;
        };
        assert_eq!(row.state, JobState::Succeeded, "{row:?}");
        let ran = (to - from).num_milliseconds() as f64 / 1000.0;
        assert!(ran >= t.seconds as f64);
        let charged = row.cu_used * 3600.0 / row.cu_rate;
        assert!(
            (charged - ran).abs() < 0.01,
            "{id} ran {ran}s and was charged for {charged}s"
        );
        if t.owner == "grace" {
            grace_total += row.cu_used;
        }
    }
    assert!(waiting > 0, "grace's limit held some of her work back");

    // The service ran from its first ready minute to its expiry.
    let intervals = env.state.store.workload_intervals(&svc.id).await.unwrap();
    assert_eq!(intervals.len(), 1);
    let i = &intervals[0];
    let ran = (i.ended_at.unwrap() - i.started_at).num_milliseconds() as f64 / 1000.0;
    let expected = (svc_stopped.unwrap() - svc_ran.unwrap()).num_milliseconds() as f64 / 1000.0;
    assert!(
        (ran - expected).abs() < 0.01,
        "the service ran {ran}s, expected {expected}s"
    );

    // The ledger's total for grace is the sum of her jobs.
    let grace = env.user("grace").await;
    let usage = quark_server::usage::summary(&env.state, &grace, &env.state.policy_of(&grace))
        .await
        .unwrap();
    assert!(
        (usage.week.used.0 - grace_total).abs() < 1e-3,
        "{} != {grace_total}",
        usage.week.used.0
    );
}
