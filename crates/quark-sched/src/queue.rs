use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use chrono::TimeDelta;
use quark_model::{
    AfterPolicy, Job, JobState, Priority, Queue, QueueEntry, QueueInfo, Resources, WindowUsage,
    job::reason,
};

use crate::{
    Kind, Pod, Reservation, Snapshot, Time,
    accounting::{Budget, quota_message},
    deadline,
    placement::{Room, Shape},
    preemption::{cap, displace},
    rate,
};

/// Atomic decisions in queue order. Stop all victims before creating any
/// workers. Replan if a stop fails or the snapshot is stale.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Jobs whose workers all fit.
    pub start: Vec<Start>,
    /// Jobs that can no longer satisfy a dependency.
    pub fail: Vec<Failure>,
    /// Running job ids to stop in full and requeue with reason preempted.
    pub preempt: Vec<String>,
    /// Every remaining job and its current reason. Start estimates assume
    /// successful runs to deadline. Quota-only retries stop after 62 days
    /// without a change, leaving distant or unknown start times unset.
    pub waiting: Vec<Waiting>,
}

/// Placement and commitment for a whole job.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    /// Job id.
    pub id: String,
    /// Node names in worker index order, including repeats.
    pub nodes: Vec<String>,
    /// Total rate and time span for all workers.
    pub reservation: Reservation,
}

/// A terminal scheduling decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Job id.
    pub id: String,
    /// Stable model reason.
    pub reason: &'static str,
    /// Explanation for the owner.
    pub message: String,
}

/// A job that should remain queued.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    /// Job id.
    pub id: String,
    /// Stable model reason.
    pub reason: &'static str,
    /// Explanation for the owner.
    pub message: String,
    /// Position among remaining jobs, blockers and predicted start.
    pub queue: QueueInfo,
}

/// Compute a pass, then forecast outstanding starts without changing the decisions.
pub fn plan(snapshot: &Snapshot) -> Plan {
    simulate(snapshot, None).0
}

pub(crate) fn order(job: &Job) -> (Reverse<Priority>, Time, &str) {
    (Reverse(job.spec.priority), job.submitted_at, &job.id)
}

/// View the actual queue before applying the plan. Ready jobs are pending with
/// an estimate of now. The caller redacts private fields for other users.
pub fn queue_view(snapshot: &Snapshot) -> Queue {
    let decisions = plan(snapshot);
    let mut queue = Queue {
        running: Vec::new(),
        waiting: Vec::new(),
    };
    let mut jobs: Vec<_> = snapshot.jobs.iter().collect();
    jobs.sort_by(|a, b| order(a).cmp(&order(b)));
    for job in jobs {
        if job.state.is_active() {
            queue.running.push(job.clone());
        } else if job.state == JobState::Queued {
            let mut job = job.clone();
            let position = queue.waiting.len() as u32 + 1;
            let (code, message, mut info) =
                if let Some(w) = decisions.waiting.iter().find(|w| w.id == job.id) {
                    (w.reason, w.message.clone(), w.queue.clone())
                } else if let Some(f) = decisions.fail.iter().find(|f| f.id == job.id) {
                    (
                        f.reason,
                        f.message.clone(),
                        QueueInfo {
                            position,
                            waiting_on: vec![],
                            estimated_start: None,
                        },
                    )
                } else {
                    (
                        reason::PENDING,
                        "All workers can start now.".into(),
                        QueueInfo {
                            position,
                            waiting_on: vec![],
                            estimated_start: Some(snapshot.now),
                        },
                    )
                };
            info.position = position;
            job.reason = Some(code.into());
            job.message = Some(message);
            job.queue = Some(info);
            queue.waiting.push(QueueEntry { position, job });
        }
    }
    queue
}

pub(crate) struct Quote {
    pub windows: [WindowUsage; 2],
    pub within_limits: bool,
}

/// Mutable only inside one simulation. Ledger charges before snapshot.now
/// stay fixed. Later charges come from the spans in each owner's budget.
struct World<'a> {
    snapshot: &'a Snapshot,
    now: Time,
    pods: Vec<Pod>,
    queue: Vec<&'a Job>,
    states: BTreeMap<String, JobState>,
    budgets: BTreeMap<String, Budget>,
    quota_retry: Option<Time>,
}

impl<'a> World<'a> {
    fn new(snapshot: &'a Snapshot) -> Self {
        let mut queue: Vec<_> = snapshot
            .jobs
            .iter()
            .filter(|j| j.state == JobState::Queued)
            .collect();
        queue.sort_by(|a, b| order(a).cmp(&order(b)));
        let mut states = snapshot.dependencies.clone();
        states.extend(snapshot.jobs.iter().map(|j| (j.id.clone(), j.state)));
        // A later, lower-priority prerequisite can already be doomed.
        // Propagate terminal failures before ordering admission decisions.
        let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for job in &queue {
            if !job.held && job.spec.after_policy == AfterPolicy::Succeeded {
                for dep in &job.spec.after {
                    dependents.entry(dep).or_default().push(&job.id);
                }
            }
        }
        let mut failed: Vec<_> = dependents
            .keys()
            .copied()
            .filter(|id| {
                states
                    .get(*id)
                    .is_some_and(|s| s.is_terminal() && *s != JobState::Succeeded)
            })
            .collect();
        while let Some(id) = failed.pop() {
            for child in dependents.remove(id).unwrap_or_default() {
                if states.insert(child.to_owned(), JobState::Failed) == Some(JobState::Queued) {
                    failed.push(child);
                }
            }
        }
        let mut budgets = BTreeMap::new();
        for j in snapshot.jobs.iter().filter(|j| !j.state.is_terminal()) {
            if let Some(owner) = snapshot.owners.get(&j.owner) {
                budgets
                    .entry(j.owner.clone())
                    .or_insert_with(|| Budget::new(&j.owner, owner, snapshot));
            }
        }
        Self {
            snapshot,
            now: snapshot.now,
            pods: snapshot.pods.clone(),
            queue,
            states,
            budgets,
            quota_retry: None,
        }
    }

    fn running(&self, owner: &str, at: Option<Time>) -> BTreeSet<&str> {
        self.pods
            .iter()
            .filter(|p| {
                p.kind == Kind::Job
                    && p.owner == owner
                    && at.zip(p.deadline).is_none_or(|(time, end)| time < end)
            })
            .map(|p| p.id.as_str())
            .collect()
    }

    fn start(&mut self, job: &Job, start: &Start, victims: &[String]) {
        self.pods.retain(|p| {
            if !victims.contains(&p.id) {
                return true;
            }
            if let Some(budget) = self.budgets.get_mut(&p.owner) {
                budget.stop(&p.id, self.now);
            }
            self.states.insert(p.id.clone(), JobState::Queued);
            false
        });
        if let Some(budget) = self.budgets.get_mut(&job.owner) {
            budget.add(&job.id, start.reservation);
        }
        self.states.insert(job.id.clone(), JobState::Running);
        for node in &start.nodes {
            self.pods.push(Pod {
                id: job.id.clone(),
                kind: Kind::Job,
                owner: job.owner.clone(),
                node: node.clone(),
                resources: job.spec.resources,
                rate: self.snapshot.settings.cu.rate(&job.spec.resources),
                priority: job.spec.priority,
                preemptible: job.spec.preemptible,
                started_at: self.now,
                deadline: start.reservation.end,
            });
        }
    }

    fn advance(&mut self, until: Time) {
        self.now = until;
        self.pods.retain(|p| {
            if p.deadline.is_some_and(|end| end <= until) {
                if p.kind == Kind::Job {
                    self.states.insert(p.id.clone(), JobState::Succeeded);
                }
                return false;
            }
            true
        });
    }

    fn pass(&mut self, probe: Option<&str>) -> (Plan, Option<Quote>) {
        let mut plan = Plan::default();
        let mut quote = None;
        let mut shadows: Vec<Shadow> = Vec::new();
        self.quota_retry = None;
        for i in 0..self.queue.len() {
            let job = self.queue[i];
            let request = Reservation {
                rate: rate(
                    self.snapshot.settings.cu.rate(&job.spec.resources),
                    job.spec.workers,
                ),
                start: self.now,
                end: deadline(self.now, job.max_runtime),
            };
            if probe == Some(&job.id)
                && let Some(b) = self.budgets.get(&job.owner)
            {
                quote = Some(Quote {
                    windows: b.quote(request),
                    within_limits: request.end.is_some() && b.check(request, None).is_ok(),
                });
            }
            let mut wait = |reason, message, waiting_on| {
                let position = plan.waiting.len() as u32 + 1;
                plan.waiting.push(Waiting {
                    id: job.id.clone(),
                    reason,
                    message,
                    queue: QueueInfo {
                        position,
                        waiting_on,
                        estimated_start: None,
                    },
                });
            };
            if job.held {
                wait(
                    reason::HELD,
                    "This job is on hold. Release it to resume scheduling.".into(),
                    vec![],
                );
                continue;
            }
            let state = |id: &String| self.states.get(id).copied().unwrap_or(JobState::Queued);
            if job.spec.after_policy == AfterPolicy::Succeeded
                && let Some(dep) = job
                    .spec
                    .after
                    .iter()
                    .find(|id| state(id).is_terminal() && state(id) != JobState::Succeeded)
            {
                plan.fail.push(Failure { id: job.id.clone(), reason: reason::DEPENDENCY_FAILED,
                    message: format!("Dependency {dep} did not succeed. Run it again first: in a pipeline that runs this job again too.") });
                self.states.insert(job.id.clone(), JobState::Failed);
                continue;
            }
            let deps: Vec<_> = job
                .spec
                .after
                .iter()
                .filter(|id| !state(id).is_terminal())
                .cloned()
                .collect();
            if !deps.is_empty() {
                wait(
                    reason::DEPENDENCY,
                    format!("This job is waiting for {} to finish.", deps.join(", ")),
                    deps,
                );
                continue;
            }
            let Some(account) = self.snapshot.owners.get(&job.owner) else {
                wait(
                    reason::QUOTA,
                    "The owner's policy is missing. Refresh the account before scheduling.".into(),
                    vec![],
                );
                continue;
            };
            let running = self.running(&job.owner, None);
            if running.len() >= account.policy.max_running_jobs as usize {
                wait(
                    reason::CONCURRENCY,
                    format!(
                        "The owner has reached the limit of {} running jobs.",
                        account.policy.max_running_jobs
                    ),
                    running.into_iter().map(str::to_owned).collect(),
                );
                continue;
            }
            let Some(end) = request.end else {
                wait(
                    reason::QUOTA,
                    "This runtime cannot be reserved. Choose a shorter positive runtime.".into(),
                    vec![],
                );
                continue;
            };
            if let Err(w) = self.budgets[&job.owner].check(request, None) {
                wait(reason::QUOTA, quota_message(w), vec![]);
                // A request can begin before reset when just its tail spills
                // into the next window. Try that instant as well as boundaries.
                let remaining = w.remaining.unwrap_or_default().0;
                let seconds = (remaining * 3600.0 / request.rate.0).floor() as i64;
                let retry = if w.start > self.now {
                    w.start
                } else {
                    let tail =
                        TimeDelta::try_seconds(seconds).and_then(|d| w.end.checked_sub_signed(d));
                    tail.filter(|&t| t > self.now).unwrap_or(w.end)
                };
                self.quota_retry = Some(self.quota_retry.map_or(retry, |old| old.min(retry)));
                continue;
            }
            let shape = Shape::job(job, self.snapshot);
            let mut room = shape.room(&self.pods, None, &[]);
            let fits_alone = shape.fits(&room);
            let can_preempt = !fits_alone
                && self.snapshot.settings.queue.preemption
                && job.spec.priority == Priority::Urgent
                && account.policy.preempt;
            let mut limits = shape.idle.clone();
            let mut blockers = Vec::new();
            // In a full cluster most jobs cannot start even without the
            // queue. Avoid comparing every such pair at every forecast step.
            if fits_alone || can_preempt {
                for shadow in &shadows {
                    if shadow.restrict(self, job, request, &mut limits) {
                        blockers.push(shadow.job.id.clone());
                    }
                    if !shape.fits(&limits) {
                        break;
                    }
                }
            }
            cap(&mut room, &limits);
            let placement = shape
                .place(room, None)
                .map(|nodes| (nodes, vec![]))
                .or_else(|| {
                    if can_preempt && shape.fits(&limits) {
                        displace(&shape, &self.pods, &limits)
                    } else {
                        None
                    }
                });
            if let Some((nodes, victims)) = placement {
                let start = Start {
                    id: job.id.clone(),
                    nodes,
                    reservation: request,
                };
                self.start(job, &start, &victims);
                for shadow in &mut shadows {
                    shadow.consume(&start, job.spec.resources, end);
                }
                plan.preempt.extend(victims);
                plan.start.push(start);
            } else if fits_alone && !blockers.is_empty() {
                wait(
                    reason::BEHIND,
                    format!(
                        "Starting now would take room reserved for {}.",
                        blockers.join(", ")
                    ),
                    blockers,
                );
            } else {
                wait(
                    reason::CAPACITY,
                    format!(
                        "The job needs {} worker slots with {} per slot. Eligible nodes do not have enough free room.",
                        shape.count, shape.unit
                    ),
                    vec![],
                );
                if shape.idle.values().any(|r| shape.unit.fits_in(r)) {
                    shadows.push(Shadow::new(self, job, &shape, request));
                }
            }
        }
        self.queue
            .retain(|j| self.states[&j.id] == JobState::Queued);
        // Only the forecast needs another pass. A displaced job keeps
        // its original order and retries for its full admitted runtime.
        if !plan.preempt.is_empty() {
            self.queue.extend(
                self.snapshot
                    .jobs
                    .iter()
                    .filter(|j| plan.preempt.contains(&j.id)),
            );
            self.queue.sort_by(|a, b| order(a).cmp(&order(b)));
        }
        (plan, quote)
    }
}

/// Room left after protecting one earlier job's earliest placement. Subsequent
/// backfills share this allowance, so two individually safe starts stay safe together.
struct Shadow<'a> {
    job: &'a Job,
    slack: Room,
    reservation: Option<Reservation>,
}

impl<'a> Shadow<'a> {
    fn new(world: &World, job: &'a Job, shape: &Shape, request: Reservation) -> Self {
        let mut slack = shape.idle.clone();
        slack.retain(|_, r| shape.unit.fits_in(r));
        let mut reservation = None;
        if world.snapshot.settings.queue.backfill {
            let mut times: Vec<_> = world
                .pods
                .iter()
                .filter(|p| slack.contains_key(&p.node))
                .filter_map(|p| p.deadline)
                .filter(|&t| t > world.now)
                .collect();
            times.sort_unstable();
            times.dedup();
            let first =
                times.partition_point(|&t| !shape.fits(&shape.room(&world.pods, Some(t), &[])));
            if let Some(&at) = times.get(first)
                && let Some(end) = deadline(at, job.max_runtime)
            {
                let room = shape.room(&world.pods, Some(at), &[]);
                if let Some(nodes) = shape.place(room.clone(), None) {
                    slack = room;
                    for node in nodes {
                        if let Some(r) = slack.get_mut(&node) {
                            *r = r.saturating_sub(&shape.unit);
                        }
                    }
                    reservation = Some(Reservation {
                        start: at,
                        end: Some(end),
                        ..request
                    });
                }
            }
        }
        if reservation.is_none() {
            slack.values_mut().for_each(|r| *r = Resources::ZERO);
        }
        Self {
            job,
            slack,
            reservation,
        }
    }

    fn restrict(&self, world: &World, job: &Job, request: Reservation, limits: &mut Room) -> bool {
        if let Some(protected) = self.reservation {
            let overlaps = request.end.is_none_or(|t| t > protected.start);
            // Room alone is insufficient when a backfill would spend the
            // same owner's last reservation or concurrency slot.
            if job.owner == self.job.owner {
                let budget = &world.budgets[&job.owner];
                let max = world.snapshot.owners[&job.owner].policy.max_running_jobs as usize;
                if (overlaps && world.running(&job.owner, Some(protected.start)).len() + 1 >= max)
                    || (budget.check(protected, None).is_ok()
                        && budget.check(protected, Some(request)).is_err())
                {
                    limits.values_mut().for_each(|r| *r = Resources::ZERO);
                    return true;
                }
            }
            if !overlaps {
                return false;
            }
        }
        let shared = limits
            .iter()
            .any(|(n, r)| self.slack.get(n).is_some_and(|free| !r.fits_in(free)));
        cap(limits, &self.slack);
        shared
    }

    fn consume(&mut self, start: &Start, unit: Resources, end: Time) {
        if self.reservation.is_some_and(|s| end > s.start) {
            for n in &start.nodes {
                if let Some(r) = self.slack.get_mut(n) {
                    *r = r.saturating_sub(&unit);
                }
            }
        }
    }
}

pub(crate) fn simulate(snapshot: &Snapshot, probe: Option<&str>) -> (Plan, Option<Quote>) {
    let mut world = World::new(snapshot);
    let (mut result, quote) = world.pass(probe);
    let mut pending: BTreeMap<_, _> = result
        .waiting
        .iter_mut()
        .map(|w| (w.id.clone(), w))
        .collect();
    let mut last_change = world.now;
    let mut requeued = !result.preempt.is_empty();
    while !pending.is_empty() && !world.queue.is_empty() {
        if let Some(id) = probe
            && !pending.contains_key(id)
        {
            break;
        }
        let release = world
            .pods
            .iter()
            .filter_map(|p| p.deadline)
            .filter(|&t| t > world.now)
            .min();
        // Avoid chasing quota resets forever for a job that can never fit.
        // Two full calendar months without a start cover both window types.
        let retry = world
            .quota_retry
            .filter(|t| *t - last_change <= TimeDelta::days(62));
        let next = if requeued {
            world.now
        } else if let Some(t) = release.into_iter().chain(retry).min() {
            world.advance(t);
            t
        } else {
            break;
        };
        let (pass, _) = world.pass(None);
        requeued = !pass.preempt.is_empty();
        if !pass.start.is_empty() || !pass.fail.is_empty() || Some(next) == release {
            last_change = next;
        }
        for start in pass.start {
            if let Some(w) = pending.remove(&start.id) {
                w.queue.estimated_start = Some(next);
            }
        }
    }
    (result, quote)
}

pub(crate) fn starts_now(snapshot: &Snapshot, id: &str) -> bool {
    World::new(snapshot)
        .pass(None)
        .0
        .start
        .iter()
        .any(|s| s.id == id)
}
