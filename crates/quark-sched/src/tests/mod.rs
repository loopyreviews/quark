use super::*;
use quark_model::{
    CuInfo, Role, Runtime, Service, ServiceSpec, ServiceState, WindowKind, cu::week_window,
    job::reason,
};

fn now() -> Time {
    "2026-12-20T23:00:00Z".parse().unwrap()
}

fn hours(h: i64) -> TimeDelta {
    TimeDelta::hours(h)
}

fn cpu(cores: u32) -> Resources {
    Resources::new(cores * 1000, 1024, 0)
}

fn node(name: &str, cores: u32) -> Node {
    let size = Resources::new(cores * 1000, 32 * 1024, 0);
    Node {
        name: name.into(),
        ready: true,
        schedulable: true,
        pool: "default".into(),
        runtimes: vec![Runtime::Container],
        capacity: size,
        allocatable: size,
        reserve: Resources::ZERO,
        other: Resources::ZERO,
        allocated: Resources::ZERO,
        free: Resources::ZERO,
        capacity_rate: Cu::ZERO,
        rate: Cu::ZERO,
        usage: None,
        workloads: 0,
        labels: Default::default(),
        info: Default::default(),
        first_seen_at: now(),
        last_seen_at: now(),
    }
}

fn cluster(cores: &[u32]) -> Snapshot {
    Snapshot {
        now: now(),
        nodes: cores
            .iter()
            .enumerate()
            .map(|(i, &n)| node(&format!("n{i}"), n))
            .collect(),
        owners: ["ada", "grace"]
            .into_iter()
            .map(|name| {
                (
                    name.into(),
                    Owner {
                        policy: Policy::default_for(Role::Admin),
                        ledger: vec![],
                    },
                )
            })
            .collect(),
        ..Default::default()
    }
}

fn pod(id: &str, node: &str, cores: u32, remaining: i64) -> Pod {
    Pod {
        id: id.into(),
        kind: Kind::Job,
        owner: "ada".into(),
        node: node.into(),
        resources: cpu(cores),
        rate: Cu(f64::from(cores)),
        priority: Priority::Low,
        preemptible: true,
        started_at: now() - hours(1),
        deadline: Some(now() + hours(remaining)),
    }
}

fn service() -> Service {
    Service {
        id: "s".into(),
        owner: "ada".into(),
        owner_avatar_url: None,
        spec: ServiceSpec::new("demo", "ada/demo", 8080, cpu(1)),
        state: ServiceState::Running,
        reason: None,
        message: None,
        ready_replicas: 1,
        urls: vec![],
        internal_address: String::new(),
        image: "ada/demo".into(),
        expires_at: Some(now() + hours(1)),
        cu: CuInfo::default(),
        nodes: vec!["n0".into()],
        created_at: now(),
        updated_at: now(),
        url: None,
    }
}

#[test]
fn ledger_clips_and_reservations_split_at_midnight() {
    let mut s = cluster(&[4]);
    let week = week_window(s.now);
    let ledger = vec![
        Interval {
            rate: Cu(2.),
            start: week.start - hours(3),
            end: Some(week.start + hours(1)),
        },
        Interval {
            rate: Cu(3.),
            start: s.now - hours(1),
            end: None,
        },
        Interval {
            rate: Cu(9.),
            start: s.now,
            end: Some(s.now - hours(1)),
        },
    ];
    s.owners.get_mut("ada").unwrap().ledger = ledger;
    s.pods = vec![
        pod("a", "n0", 2, 3),
        Pod {
            kind: Kind::Service,
            deadline: None,
            ..pod("s", "n0", 1, 0)
        },
    ];
    s.settings.cu.cpu_core = 5.;
    let summary = usage_summary("ada", &s).unwrap();
    assert_eq!(summary.rate, Cu(3.));
    assert_eq!((summary.week.used, summary.week.reserved), (Cu(5.), Cu(3.)));
    assert_eq!(
        (summary.month.used, summary.month.reserved),
        (Cu(11.), Cu(6. + 265.))
    );
    assert_eq!(summary.week.remaining, None);
    let r = Reservation {
        rate: Cu(2.),
        start: now(),
        end: Some(now() + hours(3)),
    };
    assert_eq!(r.in_window(week), Cu(2.));
    assert_eq!(r.in_window(week_window(week.end)), Cu(4.));
    assert_eq!(capacity(&s).week_used, Cu(5.));
    assert!(window_usage("linus", WindowKind::Month, &s).is_none());
}

#[test]
fn node_and_cluster_use_real_holes_and_count_workloads_once() {
    let mut s = cluster(&[8, 4, 10]);
    s.nodes[0].reserve = cpu(2);
    s.nodes[0].other = cpu(1);
    s.nodes[1].allocatable.memory.0 = 2048;
    s.nodes[2].schedulable = false;
    s.pods = vec![
        pod("a", "n0", 2, 2),
        pod("a", "n0", 2, 2),
        Pod {
            kind: Kind::Service,
            ..pod("s", "n2", 1, 1)
        },
    ];
    let view = node_view(&s.nodes[0], &s);
    assert_eq!(
        (view.workloads, view.allocated, view.free.cpu.0),
        (1, cpu(2).times(2), 1000)
    );
    let c = capacity(&s);
    assert_eq!(
        (c.nodes, c.nodes_ready, c.running_jobs, c.services),
        (3, 3, 1, 1)
    );
    assert_eq!(
        (c.schedulable.cpu.0, c.allocated.cpu.0, c.free.cpu.0),
        (9000, 5000, 5000)
    );
    assert_eq!(c.largest_free, view.free);
    assert_eq!((c.rate, c.capacity_rate), (Cu(5.), Cu(19.)));
    s.nodes[0].other = cpu(10);
    assert_eq!(node_view(&s.nodes[0], &s).free.cpu.0, 0);
}

#[test]
fn service_spread_scale_and_one_at_a_time_rollout() {
    let mut s = cluster(&[2, 2]);
    let mut svc = service();
    svc.spec.replicas = 3;
    assert_eq!(
        admit_service(&svc.spec, "ada", &s).unwrap(),
        ["n0", "n1", "n0"]
    );
    s.pods.push(Pod {
        kind: Kind::Service,
        ..pod("s", "n0", 1, 1)
    });
    assert_eq!(admit_scale_up(&svc, &s).unwrap(), ["n1", "n0"]);
    assert_eq!(admit_rollout(&svc, &s).unwrap(), "n1");
    svc.spec.resources = cpu(2);
    assert_eq!(
        admit_scale_up(&svc, &s).unwrap_err().reason(),
        reason::CAPACITY
    );
    assert_eq!(admit_rollout(&svc, &s).unwrap(), "n1");
    s.owners.get_mut("ada").unwrap().policy.cu_monthly = Some(Cu(2.));
    assert_eq!(admit_rollout(&svc, &s).unwrap_err().reason(), reason::QUOTA);
    svc.expires_at = Some(now() + TimeDelta::minutes(30));
    assert_eq!(admit_rollout(&svc, &s).unwrap(), "n1");
    svc.expires_at = Some(now());
    assert!(admit_rollout(&svc, &s).is_err());
}

#[test]
fn services_reserve_across_boundaries_and_until_renewal() {
    let mut s = cluster(&[4]);
    let mut spec = service().spec;
    s.owners.get_mut("ada").unwrap().policy.cu_weekly = Some(Cu(1.));
    for (h, ok) in [(1, true), (2, true), (3, false)] {
        spec.ttl = Some(DurationSecs::from_hours(h));
        assert_eq!(admit_service(&spec, "ada", &s).is_ok(), ok);
    }
    spec.persistent = true;
    spec.ttl = None;
    assert!(admit_service(&spec, "ada", &s).is_ok());
    s.now += hours(1);
    assert_eq!(
        admit_service(&spec, "ada", &s).unwrap_err().reason(),
        reason::QUOTA
    );
}

mod scheduling;

fn job(id: &str, owner: &str, cores: u32, h: u64) -> Job {
    let mut spec = quark_model::JobSpec::new(id, "ada/train", cpu(cores));
    spec.max_runtime = Some(DurationSecs::from_hours(h));
    Job {
        id: id.into(),
        owner: owner.into(),
        owner_avatar_url: None,
        spec,
        state: JobState::Queued,
        reason: None,
        message: None,
        held: false,
        queue: None,
        cu: CuInfo::default(),
        max_runtime: DurationSecs::from_hours(h),
        image: None,
        attempt: 0,
        exit_code: None,
        nodes: vec![],
        submitted_at: now(),
        admitted_at: None,
        started_at: None,
        finished_at: None,
        url: None,
    }
}
mod properties;
