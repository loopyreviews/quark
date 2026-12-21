use quark_model::{
    Cpu, Cu, CuInfo, CuMode, DurationSecs, Estimate, Job, JobSpec, JobState, Memory, Runtime,
    ServiceSpec, Violation, Window, WindowKind, WindowUsage, cu::consumed, job::reason,
};

use crate::{
    Kind, Reservation, Snapshot,
    accounting::Budget,
    deadline,
    placement::Shape,
    queue::{order, simulate, starts_now},
    rate,
};

/// Estimate a new submission, ordered after existing ids at an exact timestamp tie.
/// Dependency ids and bound volumes are resolved from the same snapshot as plan.
pub fn estimate(spec: &JobSpec, owner: &str, snapshot: &Snapshot) -> Estimate {
    let runtime = spec
        .max_runtime
        .unwrap_or(snapshot.settings.defaults.job_max_runtime);
    let job = Job {
        id: "~estimate".into(),
        owner: owner.into(),
        owner_avatar_url: None,
        spec: spec.clone(),
        state: JobState::Queued,
        reason: None,
        message: None,
        held: false,
        queue: None,
        cu: CuInfo::default(),
        max_runtime: runtime,
        image: None,
        attempt: 0,
        exit_code: None,
        nodes: vec![],
        submitted_at: snapshot.now,
        admitted_at: None,
        started_at: None,
        finished_at: None,
        url: None,
    };
    let shape = Shape::job(&job, snapshot);
    let mut violations = spec.validate();
    if let Some(account) = snapshot.owners.get(owner) {
        violations.extend(account.policy.check_job(spec, runtime));
        if snapshot
            .jobs
            .iter()
            .filter(|j| j.state == JobState::Queued && j.owner == owner)
            .count()
            >= account.policy.max_queued_jobs as usize
        {
            violations.push(Violation::new(
                "",
                "queue_full",
                "The owner's queue is full. Wait for a job to start or cancel a queued job.",
            ));
        }
    }
    let mut estimate = base(snapshot, owner, &shape, runtime, false, violations);
    estimate.queue_ahead = snapshot
        .jobs
        .iter()
        .filter(|j| j.state == JobState::Queued && order(j) < order(&job))
        .count() as u32;
    if !estimate.violations.is_empty() {
        return estimate;
    }
    let mut trial = snapshot.clone();
    let index = trial.jobs.len();
    let id = job.id.clone();
    trial.jobs.push(job);
    let (plan, quote) = simulate(&trial, Some(&id));
    if let Some(q) = quote {
        [estimate.week, estimate.month] = q.windows;
        estimate.within_limits = q.within_limits;
    }
    estimate.fits_now = plan.start.iter().any(|s| s.id == id);
    if estimate.fits_now {
        estimate.estimated_start = Some(snapshot.now);
    } else if let Some(wait) = plan.waiting.iter().find(|w| w.id == id) {
        estimate.warnings.push(wait.message.clone());
        estimate.estimated_start = wait.queue.estimated_start;
        if estimate.estimated_start.is_some() {
            estimate.warnings.push("This worst-case runtime estimate assumes jobs run until their deadlines, dependencies succeed and no new work arrives.".into());
        }
        if matches!(wait.reason, reason::BEHIND | reason::QUOTA) {
            // Both reservation cost and overlap with protected starts are
            // monotone in runtime. Prove the suggested bound using real passes.
            let mut low = 0;
            let mut high = runtime.secs();
            while high - low > 1 {
                let mid = low + (high - low) / 2;
                trial.jobs[index].max_runtime = DurationSecs(mid);
                if starts_now(&trial, &id) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            if low > 0 {
                let why = if wait.reason == reason::BEHIND {
                    "as backfill"
                } else {
                    "within quota"
                };
                let delay = estimate
                    .estimated_start
                    .map(|t| {
                        format!(
                            " The current request waits about {}.",
                            DurationSecs((t - snapshot.now).num_seconds() as u64)
                        )
                    })
                    .unwrap_or_default();
                estimate.suggestions.push(format!(
                    "With max_runtime of {} or less this job could start now {why}.{delay}",
                    DurationSecs(low)
                ));
            }
        }
    } else if let Some(fail) = plan.fail.iter().find(|f| f.id == id) {
        estimate.warnings.push(fail.message.clone());
    }
    estimate
}

/// Dry run for a new service. Persistent costs are quoted through the end of
/// this month, with each quota window independently reserved to its boundary.
pub fn estimate_service(spec: &ServiceSpec, owner: &str, snapshot: &Snapshot) -> Estimate {
    let ttl = spec.ttl.unwrap_or(snapshot.settings.defaults.service_ttl);
    let runtime = if spec.persistent {
        let end = Window::containing(WindowKind::Month, snapshot.now).end;
        DurationSecs(((end - snapshot.now).num_milliseconds() as u64).div_ceil(1000))
    } else {
        ttl
    };
    let shape = Shape::service(spec, owner, spec.replicas, snapshot);
    let mut violations = spec.validate();
    if let Some(account) = snapshot.owners.get(owner) {
        violations.extend(account.policy.check_service(spec, ttl));
    }
    let mut e = base(
        snapshot,
        owner,
        &shape,
        runtime,
        spec.persistent,
        violations,
    );
    if spec.persistent {
        e.warnings.push("Persistent services have no lifetime cap. The cost shown covers the remainder of this month.".into());
    }
    if e.violations.is_empty() {
        match crate::admit_service(spec, owner, snapshot) {
            Ok(_) => {
                e.fits_now = true;
                e.estimated_start = Some(snapshot.now);
            }
            Err(error) => e.warnings.push(error.to_string()),
        }
    }
    e
}

fn base(
    snapshot: &Snapshot,
    owner: &str,
    shape: &Shape,
    runtime: DurationSecs,
    persistent: bool,
    mut violations: Vec<Violation>,
) -> Estimate {
    let rate = rate(snapshot.settings.cu.rate(&shape.unit), shape.count);
    let end = deadline(snapshot.now, runtime);
    if !persistent && end.is_none() {
        violations.push(Violation::new(
            "",
            "invalid_duration",
            "Choose a positive duration with a representable deadline.",
        ));
    }
    let request = Reservation {
        start: snapshot.now,
        end: if persistent { None } else { end },
        rate,
    };
    let schedulable = shape.fits(&shape.idle);
    let ([week, month], within_limits) = if let Some(account) = snapshot.owners.get(owner) {
        let budget = Budget::new(owner, account, snapshot);
        if !schedulable {
            violations.push(unplaceable(snapshot, shape));
        }
        (
            budget.quote(request),
            (persistent || end.is_some()) && budget.check(request, None).is_ok(),
        )
    } else {
        violations.push(Violation::new(
            "owner",
            "unknown_owner",
            "Refresh the owner's policy before estimating this request.",
        ));
        (
            [WindowKind::Week, WindowKind::Month].map(|kind| {
                WindowUsage::new(
                    kind,
                    Window::containing(kind, snapshot.now),
                    Cu::ZERO,
                    Cu::ZERO,
                    None,
                )
            }),
            false,
        )
    };
    Estimate {
        rate,
        max_cost: consumed(rate, runtime.secs() as f64),
        max_runtime: runtime,
        schedulable,
        fits_now: false,
        estimated_start: None,
        queue_ahead: 0,
        week,
        month,
        within_limits,
        violations,
        warnings: vec![],
        suggestions: suggestions(snapshot, owner, shape),
    }
}

/// Why no node could ever hold this. A GPU count on a cluster that hands out no GPUs is said as
/// that: asking for less of anything else would not help. Where nodes offer the native runtime, a
/// job can still reach a node's own GPU, such as a Mac's, which no container on it can.
fn unplaceable(snapshot: &Snapshot, shape: &Shape) -> Violation {
    if shape.unit.gpu > 0 && snapshot.nodes.iter().all(|n| n.allocatable.gpu == 0) {
        let native = shape.kind == Kind::Job
            && snapshot
                .nodes
                .iter()
                .any(|n| n.runtimes.contains(&Runtime::Native));
        return Violation::new(
            "resources.gpu",
            reason::UNSCHEDULABLE,
            if native {
                "No node has GPUs to hand out. Leave the GPU count out; a job with the native runtime uses its node's own GPU."
            } else {
                "No node has GPUs to hand out. Leave the GPU count out."
            },
        );
    }
    Violation::new(
        "resources",
        reason::UNSCHEDULABLE,
        format!(
            "No combination of eligible nodes can place {} copies of {}. Reduce the request or change the node constraints.",
            shape.count, shape.unit
        ),
    )
}

fn suggestions(snapshot: &Snapshot, owner: &str, shape: &Shape) -> Vec<String> {
    let mut tips = Vec::new();
    let Some(account) = snapshot.owners.get(owner) else {
        return tips;
    };
    let unit = shape.unit;
    let w = snapshot.settings.cu;
    let rate = w.rate(&unit);
    if w.mode == CuMode::Max && rate.0 > 0. {
        let dominant = if rate.0 == unit.cpu.cores() * w.cpu_core {
            "CPU"
        } else if rate.0 == unit.memory.gib() * w.memory_gib {
            "Memory"
        } else {
            "GPU"
        };
        let mem =
            Memory((rate.0 * 1024. / w.memory_gib).floor() as u64).min(account.policy.max_memory);
        let cpu = Cpu((rate.0 * 1000. / w.cpu_core).floor() as u32).min(account.policy.max_cpu);
        if mem > unit.memory
            && w.rate(&quark_model::Resources {
                memory: mem,
                ..unit
            }) == rate
        {
            tips.push(format!(
                "{dominant} sets the rate. Memory up to {mem} per pod costs nothing extra."
            ));
        }
        if cpu > unit.cpu && w.rate(&quark_model::Resources { cpu, ..unit }) == rate {
            tips.push(format!(
                "{dominant} sets the rate. CPU up to {cpu} per pod costs nothing extra."
            ));
        }
    }
    let room = shape.room(&snapshot.pods, None, &[]);
    let max_cpu = room
        .values()
        .filter(|r| unit.memory <= r.memory && unit.gpu <= r.gpu)
        .map(|r| r.cpu)
        .max()
        .unwrap_or_default()
        .min(account.policy.max_cpu);
    let max_memory = room
        .values()
        .filter(|r| unit.cpu <= r.cpu && unit.gpu <= r.gpu)
        .map(|r| r.memory)
        .max()
        .unwrap_or_default()
        .min(account.policy.max_memory);
    if !max_cpu.is_zero() && unit.cpu > max_cpu {
        tips.push(format!("At the requested memory and GPU count, at most {max_cpu} CPU fits on one eligible node now within policy. Reduce CPU per pod or split the work."));
    } else if max_memory.0 >= 16 && unit.memory > max_memory {
        tips.push(format!("At the requested CPU and GPU count, at most {max_memory} memory fits per pod now within policy. Reduce memory or split the work."));
    }
    let slots = room
        .values()
        .map(|&r| shape.slots(r))
        .fold(0u32, u32::saturating_add);
    if slots > 0 && slots < shape.count {
        tips.push(format!("Current free capacity fits {slots} of the {} requested pods. Reduce the count to {slots} to fit that space.",shape.count));
    }
    tips
}
