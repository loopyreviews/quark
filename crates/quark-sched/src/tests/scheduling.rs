use super::*;
use quark_model::{AfterPolicy, CuMode, VolumeMount};

fn starts(p: &Plan) -> Vec<&str> {
    p.start.iter().map(|s| s.id.as_str()).collect()
}

#[test]
fn order_and_queue_view_keep_active_jobs_separate() {
    let mut s = cluster(&[1]);
    s.jobs = ["c", "b", "a", "d", "e"]
        .map(|id| job(id, "ada", 1, 1))
        .to_vec();
    s.jobs[0].submitted_at -= hours(2);
    s.jobs[3].spec.priority = Priority::High;
    s.jobs[4].state = JobState::Running;
    s.pods.push(pod("e", "n0", 1, 2));
    let q = queue_view(&s);
    assert_eq!(q.running[0].id, "e");
    for (i, id) in ["d", "c", "a", "b"].iter().enumerate() {
        let row = &q.waiting[i];
        let info = row.job.queue.as_ref().unwrap();
        assert_eq!(&row.job.id, id);
        assert_eq!(row.position, i as u32 + 1);
        assert_eq!(info.position, row.position);
        assert_eq!(info.estimated_start, Some(now() + hours(2 + i as i64)));
    }
    s.pods.clear();
    let q = queue_view(&s);
    assert_eq!(q.waiting[0].job.reason.as_deref(), Some(reason::PENDING));
    assert_eq!(
        q.waiting[0].job.queue.as_ref().unwrap().estimated_start,
        Some(now())
    );
}

#[test]
fn held_dependency_concurrency_quota_and_capacity_precedence() {
    let mut s = cluster(&[1]);
    s.jobs.push(job("a", "ada", 2, 2));
    s.jobs[0].spec.after = vec!["dep".into(), "other".into()];
    s.dependencies.insert("other".into(), JobState::Failed);
    s.jobs[0].held = true;
    s.owners.get_mut("ada").unwrap().policy.max_running_jobs = 0;
    s.owners.get_mut("ada").unwrap().policy.cu_weekly = Some(Cu::ZERO);
    assert_eq!(plan(&s).waiting[0].reason, reason::HELD);
    s.jobs[0].held = false;
    for state in [JobState::TimedOut, JobState::Cancelled, JobState::Failed] {
        s.dependencies.insert("other".into(), state);
        assert_eq!(plan(&s).fail[0].reason, reason::DEPENDENCY_FAILED);
    }
    s.jobs[0].spec.after_policy = AfterPolicy::Finished;
    let p = plan(&s);
    assert_eq!(p.waiting[0].reason, reason::DEPENDENCY);
    assert_eq!(p.waiting[0].queue.waiting_on, ["dep"]);
    s.dependencies.insert("dep".into(), JobState::Succeeded);
    assert_eq!(plan(&s).waiting[0].reason, reason::CONCURRENCY);
    s.owners.get_mut("ada").unwrap().policy.max_running_jobs = 1;
    assert_eq!(plan(&s).waiting[0].reason, reason::QUOTA);
    s.owners.get_mut("ada").unwrap().policy.cu_weekly = None;
    assert_eq!(plan(&s).waiting[0].reason, reason::CAPACITY);
}

#[test]
fn gang_placement_is_atomic_best_fit_and_obeys_every_selector() {
    let mut s = cluster(&[8, 4, 4]);
    let mut j = job("a", "ada", 3, 2);
    j.spec.workers = 4;
    s.jobs = vec![j.clone()];
    assert_eq!(plan(&s).start[0].nodes, ["n1", "n2", "n0", "n0"]);
    s.nodes.reverse();
    assert_eq!(plan(&s).start[0].nodes, ["n1", "n2", "n0", "n0"]);
    for case in 0..9 {
        let mut t = s.clone();
        let n = &mut t.nodes[0];
        match case {
            0 => n.ready = false,
            1 => n.schedulable = false,
            2 => n.runtimes = vec![Runtime::Native],
            3 => {
                n.pool = "gpu".into();
                t.jobs[0].spec.pool = Some("default".into());
            }
            4 => {
                n.pool = "gpu".into();
                t.owners.get_mut("ada").unwrap().policy.pools = Some(vec!["default".into()]);
            }
            5 => t.jobs[0].spec.node = Some("n0".into()),
            6 => n.other = cpu(2),
            7 => n.reserve = cpu(2),
            _ => n.allocatable.memory.0 = 512,
        }
        assert!(plan(&t).start.is_empty(), "{case}");
    }
    j.spec.volumes.push(VolumeMount {
        name: "data".into(),
        path: "/data".into(),
        size: None,
        read_only: false,
    });
    s.volume_nodes
        .entry("ada".into())
        .or_default()
        .insert("data".into(), "n2".into());
    j.spec.workers = 1;
    s.jobs = vec![j];
    assert_eq!(plan(&s).start[0].nodes, ["n2"]);
    s.jobs[0].spec.node = Some("n1".into());
    assert!(plan(&s).start.is_empty());
}

#[test]
fn backfill_respects_time_and_cumulative_slack() {
    for (enabled, h, expected) in [
        (true, 1, true),
        (true, 2, true),
        (true, 3, false),
        (false, 1, false),
    ] {
        let mut s = cluster(&[6]);
        s.settings.queue.backfill = enabled;
        s.pods = vec![pod("busy", "n0", 3, 2)];
        s.jobs = vec![job("a", "grace", 5, 1), job("b", "ada", 2, h)];
        let p = plan(&s);
        assert_eq!(p.waiting[0].queue.estimated_start, Some(now() + hours(2)));
        assert_eq!(starts(&p).contains(&"b"), expected);
        if !expected {
            assert_eq!(p.waiting[1].reason, reason::BEHIND);
            assert_eq!(p.waiting[1].queue.waiting_on, ["a"]);
        }
    }
    let mut s = cluster(&[6]);
    s.pods = vec![pod("busy", "n0", 3, 2)];
    s.jobs = vec![
        job("a", "grace", 5, 1),
        job("b", "ada", 1, 3),
        job("c", "ada", 1, 3),
    ];
    let p = plan(&s);
    assert_eq!(starts(&p), ["b"]);
    assert_eq!(p.waiting[1].reason, reason::BEHIND);
    assert_eq!(p.waiting[0].queue.estimated_start, Some(now() + hours(2)));
}

#[test]
fn strict_queue_allows_unrelated_nodes_and_skips_personal_blocks() {
    let mut s = cluster(&[4, 4]);
    s.settings.queue.backfill = false;
    s.pods = vec![pod("busy", "n0", 2, 2)];
    s.jobs = vec![
        job("a", "ada", 4, 1),
        job("b", "grace", 4, 1),
        job("c", "grace", 1, 1),
    ];
    s.jobs[0].spec.node = Some("n0".into());
    s.jobs[1].spec.node = Some("n1".into());
    assert_eq!(starts(&plan(&s)), ["b"]);
    s.jobs[0].held = true;
    assert_eq!(starts(&plan(&s)), ["b", "c"]);
    s.jobs[0].held = false;
    s.owners.get_mut("ada").unwrap().policy.cu_weekly = Some(Cu(2.));
    assert_eq!(starts(&plan(&s)), ["b", "c"]);
}

#[test]
fn backfill_cannot_spend_the_heads_last_concurrency_or_quota() {
    let mut s = cluster(&[6]);
    s.pods = vec![pod("busy", "n0", 3, 2)];
    s.jobs = vec![job("a", "grace", 5, 1), job("b", "grace", 1, 3)];
    s.owners.get_mut("grace").unwrap().policy.max_running_jobs = 1;
    assert_eq!(plan(&s).waiting[1].reason, reason::BEHIND);
    s.owners.get_mut("grace").unwrap().policy.max_running_jobs = 2;
    s.owners.get_mut("grace").unwrap().policy.cu_monthly = Some(Cu(5.));
    assert_eq!(plan(&s).waiting[1].reason, reason::BEHIND);
}

#[test]
fn preemption_minimizes_workloads_before_priority_then_recency() {
    let mut s = cluster(&[6]);
    s.settings.queue.preemption = true;
    s.pods = vec![
        pod("small", "n0", 1, 5),
        pod("new", "n0", 2, 5),
        pod("old", "n0", 2, 5),
    ];
    s.pods[1].started_at = now();
    s.pods[1].priority = Priority::Normal;
    s.pods[2].priority = Priority::High;
    s.jobs = vec![job("a", "grace", 3, 1)];
    assert!(plan(&s).preempt.is_empty());
    s.jobs[0].spec.priority = Priority::Urgent;
    assert_eq!(plan(&s).preempt, ["new"]);
    s.pods[2].priority = Priority::Low;
    assert_eq!(plan(&s).preempt, ["old"]);
    s.pods[1].priority = Priority::Low;
    assert_eq!(plan(&s).preempt, ["new"]);
    s.jobs[0].spec.resources = cpu(4);
    assert_eq!(plan(&s).preempt, ["new", "old"]);
    s.owners.get_mut("grace").unwrap().policy.preempt = false;
    assert!(plan(&s).preempt.is_empty());
    s.owners.get_mut("grace").unwrap().policy.preempt = true;
    s.settings.queue.preemption = false;
    assert!(plan(&s).preempt.is_empty());
}

#[test]
fn gang_victims_are_stopped_once_or_left_intact() {
    let mut s = cluster(&[4, 4]);
    s.settings.queue.preemption = true;
    s.jobs = vec![job("a", "grace", 4, 1)];
    s.jobs[0].spec.priority = Priority::Urgent;
    s.jobs[0].spec.workers = 2;
    s.pods = vec![pod("busy", "n0", 4, 1), pod("busy", "n1", 4, 1)];
    assert_eq!(plan(&s).preempt, ["busy"]);
    s.pods[1].preemptible = false;
    assert!(plan(&s).preempt.is_empty());
    assert!(plan(&s).start.is_empty());
}

#[test]
fn estimate_predicts_deadlines_reservations_and_verified_suggestions() {
    let mut s = cluster(&[6]);
    s.pods = vec![pod("busy", "n0", 3, 2)];
    s.jobs = vec![job("a", "grace", 6, 1)];
    let mut spec = job("train", "ada", 2, 3).spec;
    let e = estimate(&spec, "ada", &s);
    assert!(e.schedulable && e.within_limits && !e.fits_now);
    assert_eq!(
        (e.rate, e.max_cost, e.week.reserved, e.month.reserved),
        (Cu(2.), Cu(6.), Cu(5.), Cu(12.))
    );
    assert_eq!(e.queue_ahead, 1);
    assert_eq!(e.estimated_start, Some(now() + hours(3)));
    assert!(e.warnings.iter().any(|w| w.contains("worst-case")));
    assert!(
        e.suggestions
            .iter()
            .any(|w| w.contains("backfill") && w.contains("2h"))
    );
    assert!(e.suggestions.iter().any(|w| w.contains("4Gi")));
    spec.max_runtime = Some(DurationSecs::from_hours(2));
    assert!(estimate(&spec, "ada", &s).fits_now);
    spec.resources = cpu(7);
    let e = estimate(&spec, "ada", &s);
    assert!(!e.schedulable && !e.violations.is_empty());
    assert!(e.suggestions.iter().any(|w| w.contains("3 CPU")));
    s.settings.cu.mode = CuMode::Sum;
    assert!(
        !estimate(&spec, "ada", &s)
            .suggestions
            .iter()
            .any(|w| w.contains("nothing extra"))
    );
    spec.max_runtime = Some(DurationSecs(u64::MAX));
    assert!(!estimate(&spec, "ada", &s).fits_now);
}

#[test]
fn checks_future_limits_and_simulates_ledger_rollover() {
    let mut s = cluster(&[8]);
    s.owners.get_mut("ada").unwrap().policy.cu_weekly = Some(Cu(2.));
    s.jobs = vec![job("a", "ada", 1, 3), job("b", "ada", 1, 3)];
    let p = plan(&s);
    assert_eq!(starts(&p), ["a"]);
    assert_eq!(p.waiting[0].reason, reason::QUOTA);
    assert_eq!(
        p.waiting[0].queue.estimated_start,
        Some("2027-01-03T22:00:00Z".parse().unwrap())
    );
    let e = estimate(&job("c", "ada", 1, 3).spec, "ada", &s);
    assert_eq!(e.week.reserved, Cu(2.));
    assert!(!e.within_limits);
    s.now = "2026-12-31T23:00:00Z".parse().unwrap();
    s.owners.get_mut("ada").unwrap().policy.cu_weekly = None;
    s.owners.get_mut("ada").unwrap().policy.cu_monthly = Some(Cu(3.));
    s.jobs = vec![job("a", "ada", 1, 5)];
    assert_eq!(plan(&s).waiting[0].reason, reason::QUOTA);
    s.jobs[0].max_runtime = DurationSecs::from_hours(4);
    assert_eq!(starts(&plan(&s)), ["a"]);
    s.owners.get_mut("ada").unwrap().ledger.push(Interval {
        rate: Cu(3.),
        start: s.now - hours(1),
        end: None,
    });
    s.jobs[0].max_runtime = DurationSecs::from_hours(3);
    assert_eq!(
        plan(&s).waiting[0].queue.estimated_start,
        Some(s.now + hours(1))
    );
}

#[test]
fn sunday_training_and_a_short_preparation_chain() {
    // Grace needs the large node when Ada's current run finishes. Ada can
    // still prepare data on it now, but has only two more CU this week.
    let mut s = cluster(&[8, 2, 2]);
    s.pods = vec![pod("run", "n0", 6, 2)];
    s.owners.get_mut("ada").unwrap().policy.cu_weekly = Some(Cu(8.));
    let mut train = job("train", "grace", 8, 1);
    train.spec.priority = Priority::High;
    let mut prep = job("prep", "ada", 2, 1);
    prep.spec.node = Some("n0".into());
    let mut score = job("score", "grace", 1, 1);
    score.spec.after = vec!["prep".into()];
    let mut publish = job("publish", "grace", 1, 1);
    publish.spec.after = vec!["score".into()];
    let mut extra = job("extra", "ada", 1, 1);
    extra.spec.priority = Priority::Low;
    s.jobs = vec![extra, train, score, prep, publish];
    let p = plan(&s);
    assert_eq!(starts(&p), ["prep"]);
    assert_eq!(p.start[0].nodes, ["n0"]);
    let waits: Vec<_> = p
        .waiting
        .iter()
        .map(|w| (w.id.as_str(), w.reason, w.queue.estimated_start))
        .collect();
    assert_eq!(
        waits,
        [
            ("train", reason::CAPACITY, Some(now() + hours(2))),
            ("publish", reason::DEPENDENCY, Some(now() + hours(2))),
            ("score", reason::DEPENDENCY, Some(now() + hours(1))),
            ("extra", reason::QUOTA, Some(now() + hours(1))),
        ]
    );
}
