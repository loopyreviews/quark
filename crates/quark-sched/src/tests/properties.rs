use std::collections::BTreeSet;

use proptest::prelude::*;
use quark_model::{Window, cu::month_window};

use super::*;

/// Apply the controller's side of the contract without using scheduler internals.
fn apply(snapshot: &mut Snapshot, p: &Plan) {
    snapshot.pods.retain(|pod| !p.preempt.contains(&pod.id));
    for start in &p.start {
        let job = snapshot.jobs.iter_mut().find(|j| j.id == start.id).unwrap();
        assert_eq!(start.nodes.len(), job.spec.workers as usize);
        job.state = JobState::Starting;
        job.nodes = start.nodes.clone();
        for node in &start.nodes {
            snapshot.pods.push(Pod {
                id: start.id.clone(),
                owner: job.owner.clone(),
                kind: Kind::Job,
                node: node.clone(),
                resources: job.spec.resources,
                rate: snapshot.settings.cu.rate(&job.spec.resources),
                priority: job.spec.priority,
                preemptible: job.spec.preemptible,
                started_at: snapshot.now,
                deadline: Some(snapshot.now + TimeDelta::seconds(job.max_runtime.0 as i64)),
            });
        }
    }
}

fn check_capacity(s: &Snapshot) {
    for n in &s.nodes {
        let mut used = n.reserve.saturating_add(&n.other);
        for pod in s.pods.iter().filter(|p| p.node == n.name) {
            used = used.saturating_add(&pod.resources);
        }
        assert!(used.fits_in(&n.allocatable), "{n:?} held {used}");
    }
}

fn check_limits(s: &Snapshot, p: &Plan) {
    for start in &p.start {
        let j = s.jobs.iter().find(|j| j.id == start.id).unwrap();
        let o = &s.owners[&j.owner];
        for kind in [WindowKind::Week, WindowKind::Month] {
            let mut window = Window::containing(kind, s.now);
            while window.start < start.reservation.end.unwrap() {
                let hours_inside = |a: Time, b: Time| {
                    let span = b.min(window.end) - a.max(window.start);
                    span.num_seconds().max(0) as f64 / 3600.
                };
                let used: f64 = o
                    .ledger
                    .iter()
                    .map(|i| i.rate.0 * hours_inside(i.start, i.end.unwrap_or(s.now)))
                    .sum();
                let reserved: f64 = s
                    .pods
                    .iter()
                    .filter(|pod| pod.owner == j.owner)
                    .map(|pod| pod.rate.0 * hours_inside(s.now, pod.deadline.unwrap_or(window.end)))
                    .sum();
                assert!(used + reserved <= o.policy.cu_limit(kind).unwrap().0 + 1e-6);
                window = Window::containing(kind, window.end);
            }
        }
    }
}

proptest! {
    #[test]
    fn random_clusters_are_safe_repeatable_and_match_dry_runs(
        nodes in prop::collection::vec((4u32..16,4u64..33,0u32..4,0u32..3,0u32..4,1i64..7,any::<bool>(),any::<bool>(),0usize..4),1..6),
        jobs in prop::collection::vec((1u32..9,1u64..10,0u32..3,1u32..4,0usize..4,1u64..12,any::<bool>(),any::<bool>()),1..12),
        ledger in prop::collection::vec((1i64..900,0i64..50,0u32..8,any::<bool>()),0..6),
        backfill in any::<bool>(), preemption in any::<bool>(),
        weekly in 0u32..151, monthly in 0u32..350, concurrency in 1u32..6,
        day in 0i64..14
    ) {
        let mut s = cluster(&[]);
        s.now += TimeDelta::days(day);
        s.settings.queue.backfill = backfill;
        s.settings.queue.preemption = preemption;
        for (i,(cores,mem,gpu,reserved,other,h,service,eligible,priority)) in nodes.into_iter().enumerate() {
            let mut n = node(&format!("n{i}"),cores);
            n.allocatable = Resources::new(cores*1000,mem*1024,gpu);
            n.reserve = Resources::new(reserved*500,256,0);
            n.other = Resources::new(other*250,512,0);
            let mut p = pod(&format!("run{i}"),&n.name,1,h);
            p.deadline = Some(s.now+hours(h));
            p.preemptible = eligible;
            p.priority = Priority::ALL[priority];
            if service { p.kind = Kind::Service; }
            s.nodes.push(n);
            s.pods.push(p);
        }
        for o in s.owners.values_mut() {
            o.policy.cu_weekly = Some(Cu(weekly.into()));
            o.policy.cu_monthly = Some(Cu(monthly.into()));
            o.policy.max_running_jobs = concurrency;
            for &(age,len,rate,open) in &ledger {
                o.ledger.push(Interval {
                    rate:Cu(rate.into()), start:s.now-hours(age),
                    end:(!open).then_some(s.now-hours((age-len).max(0))),
                });
            }
        }
        for (i,(cores,mem,gpu,workers,priority,h,ada,held)) in jobs.into_iter().enumerate() {
            let mut j = job(&format!("j{i}"),if ada {"ada"} else {"grace"},cores,h);
            j.spec.priority = Priority::ALL[priority];
            j.spec.resources = Resources::new(cores*1000,mem*1024,gpu);
            j.spec.workers = workers;
            j.held = held;
            j.submitted_at = s.now - hours(1);
            s.jobs.push(j);
        }
        let mut candidate = s.jobs.pop().unwrap();
        candidate.held = false;
        candidate.submitted_at = s.now;
        let e = estimate(&candidate.spec,&candidate.owner,&s);
        s.jobs.push(candidate.clone());
        let p = plan(&s);
        prop_assert_eq!(&p,&plan(&s));
        prop_assert_eq!(e.fits_now,p.start.iter().any(|start| start.id == candidate.id));
        for id in &p.preempt {
            prop_assert!(preemption);
            let victim = s.pods.iter().find(|pod| pod.id == *id).unwrap();
            prop_assert!(victim.kind == Kind::Job && victim.preemptible && victim.priority < Priority::Urgent);
            prop_assert!(p.start.iter().any(|start| s.jobs.iter().any(|j| j.id == start.id && j.spec.priority == Priority::Urgent)));
        }
        apply(&mut s,&p);
        check_capacity(&s);
        check_limits(&s,&p);
        let mut last = p;
        for _ in 0..=s.jobs.len() {
            let next = plan(&s);
            if next.start.is_empty() {
                prop_assert!(next.preempt.is_empty());
                prop_assert_eq!(&next,&plan(&s));
                return Ok(());
            }
            prop_assert!(!last.start.is_empty());
            apply(&mut s,&next);
            check_capacity(&s);
            check_limits(&s,&next);
            last = next;
        }
        prop_assert!(false,"the pass did not reach a fixed point");
    }

    /// Compute the first instant the head fits by directly counting free cores.
    /// After all backfills, that exact instant must still have enough slots.
    #[test]
    fn backfills_preserve_earliest_start(
        nodes in prop::collection::vec((2u32..12,1u32..9,1i64..9),1..6),
        head_cpu in 1u32..8, workers in 1u32..6,
        followers in prop::collection::vec((1u32..6,1u64..14),1..9), enabled in any::<bool>()
    ) {
        let mut s = cluster(&[]);
        s.settings.queue.backfill = enabled;
        let mut times = BTreeSet::from([s.now]);
        for (i,(cores,busy,h)) in nodes.into_iter().enumerate() {
            let name = format!("n{i}");
            s.nodes.push(node(&name,cores));
            s.pods.push(pod(&format!("run{i}"),&name,busy.min(cores),h));
            times.insert(s.now+hours(h));
        }
        let slots = |state:&Snapshot,at:Time| -> u32 {
            state.nodes.iter().map(|n| {
                let busy:u32 = state.pods.iter().filter(|p| p.node==n.name && p.deadline.unwrap()>at)
                    .map(|p| p.resources.cpu.0/1000).sum();
                (n.allocatable.cpu.0/1000-busy)/head_cpu
            }).sum()
        };
        let Some(first) = times.into_iter().find(|&at| slots(&s,at) >= workers) else { return Ok(()) };
        if first == s.now { return Ok(()) }
        let mut head = job("head","grace",head_cpu,1);
        head.spec.priority = Priority::High;
        head.spec.workers = workers;
        s.jobs.push(head);
        for (i,(cores,h)) in followers.into_iter().enumerate() {
            s.jobs.push(job(&format!("f{i}"),"ada",cores,h));
        }
        let p = plan(&s);
        prop_assert_eq!(p.waiting[0].reason,reason::CAPACITY);
        prop_assert_eq!(p.waiting[0].queue.estimated_start,Some(first));
        if !enabled {
            for start in &p.start {
                for name in &start.nodes {
                    let n = s.nodes.iter().find(|n| &n.name == name).unwrap();
                    prop_assert!(n.allocatable.cpu.0 < head_cpu*1000);
                }
            }
        }
        apply(&mut s,&p);
        prop_assert!(slots(&s,first) >= workers);
        check_capacity(&s);
    }

    #[test]
    fn minimum_preemption_matches_exhaustive_subsets(
        workloads in prop::collection::vec((1u32..6,any::<bool>(),any::<bool>(),0usize..4),1..9),
        wanted in 1u32..16
    ) {
        let total:u32 = workloads.iter().map(|x| x.0).sum();
        let mut s = cluster(&[total]);
        s.settings.queue.preemption = true;
        for (i,(cores,service,can_stop,priority)) in workloads.into_iter().enumerate() {
            let mut p = pod(&format!("p{i}"),"n0",cores,1);
            p.kind = if service { Kind::Service } else { Kind::Job };
            p.priority = Priority::ALL[priority];
            p.preemptible = can_stop;
            s.pods.push(p);
        }
        let mut j = job("a","grace",wanted,1);
        j.spec.priority = Priority::Urgent;
        s.jobs.push(j);
        let legal:Vec<_> = s.pods.iter().filter(|p| p.kind == Kind::Job && p.preemptible && p.priority < Priority::Urgent).collect();
        let minimum = (0u32..(1<<legal.len())).filter(|mask| {
            legal.iter().enumerate().filter(|(i,_)| mask & (1<<i) != 0)
                .map(|(_,p)| p.resources.cpu.0).sum::<u32>() >= wanted*1000
        }).map(u32::count_ones).min();
        let p = plan(&s);
        prop_assert_eq!(p.start.is_empty(),minimum.is_none());
        prop_assert_eq!(p.preempt.len() as u32,minimum.unwrap_or(0));
        for id in &p.preempt {
            prop_assert!(legal.iter().any(|pod| pod.id == *id));
        }
    }

    #[test]
    fn ledger_matches_hour_by_hour_sum(
        rows in prop::collection::vec((1i64..1000,1i64..48,any::<bool>(),1u32..10),0..10)
    ) {
        let ledger:Vec<_> = rows.into_iter().map(|(age,len,open,rate)| Interval {
            rate:Cu(rate.into()), start:now()-hours(age), end:(!open).then_some(now()-hours(age-len)),
        }).collect();
        for window in [week_window(now()),month_window(now())] {
            let mut expected = 0.;
            let mut t = window.start;
            while t < now() {
                for i in &ledger {
                    if i.start <= t && i.end.is_none_or(|end| end > t) { expected += i.rate.0; }
                }
                t += hours(1);
            }
            prop_assert_eq!(usage_in_window(&ledger,window,now()),Cu(expected));
        }
    }
}
