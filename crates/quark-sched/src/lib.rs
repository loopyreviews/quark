//! Deterministic admission over a point-in-time snapshot. The caller validates specs,
//! resolves references and enforces submission policy before adding jobs to the queue.
//! No decision takes effect until the caller commits it against that same snapshot.

#![deny(missing_docs)]

mod accounting;
mod estimate;
pub use estimate::{estimate, estimate_service};
mod placement;
mod preemption;
mod queue;
pub use queue::{Failure, Plan, Start, Waiting, plan, queue_view};
mod service;

pub use accounting::{Interval, Reservation, usage_in_window, usage_summary, window_usage};
pub use placement::{capacity, node_view};
pub use service::{AdmissionError, admit_rollout, admit_scale_up, admit_service};

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use quark_model::{Cu, DurationSecs, Job, JobState, Node, Policy, Priority, Resources, Settings};

type Time = DateTime<Utc>;

/// The effective policy and the ledger of one user.
#[derive(Clone, Debug)]
pub struct Owner {
    /// Role policy with per-user overrides applied.
    pub policy: Policy,
    /// Include all intervals overlapping either current window, including open ones.
    pub ledger: Vec<Interval>,
}

/// What holds a pod. Services are never preemption targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One worker of a job.
    Job,
    /// One replica of a service.
    Service,
}

/// One admitted pod, including starting pods. Workers share their job's id and deadline.
#[derive(Clone, Debug, PartialEq)]
pub struct Pod {
    /// Job or service id.
    pub id: String,
    /// Workload type.
    pub kind: Kind,
    /// Username.
    pub owner: String,
    /// Node selected at admission.
    pub node: String,
    /// Resources held by this pod alone.
    pub resources: Resources,
    /// Rate fixed at admission, even if the platform weights have changed.
    pub rate: Cu,
    /// Job priority. Ignored for services.
    pub priority: Priority,
    /// Whether an urgent job may displace this job.
    pub preemptible: bool,
    /// Start time, or admission time while starting.
    pub started_at: Time,
    /// Job deadline or service expiry. Only persistent services have no end.
    pub deadline: Option<Time>,
}

/// Inputs taken together at one instant. Each node and job appears once. The pod
/// list is authoritative for resources, reservations and active workload counts.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// UTC decision time.
    pub now: Time,
    /// Platform defaults, weights and queue switches.
    pub settings: Settings,
    /// Fold the cluster cordon into each node's schedulable flag. Derived fields are ignored.
    pub nodes: Vec<Node>,
    /// All admitted workers and replicas, one row per pod.
    pub pods: Vec<Pod>,
    /// Queued and active jobs for the queue view. Use resolved ids in spec.after.
    pub jobs: Vec<Job>,
    /// States of dependencies outside jobs. Unknown dependencies keep waiting.
    pub dependencies: BTreeMap<String, JobState>,
    /// Effective accounts keyed by username. Missing owners cannot start work.
    pub owners: BTreeMap<String, Owner>,
    /// Bound volumes by username, then volume name, with the required node as value.
    pub volume_nodes: BTreeMap<String, BTreeMap<String, String>>,
}

fn deadline(now: Time, duration: DurationSecs) -> Option<Time> {
    let delta = TimeDelta::try_seconds(duration.secs().try_into().ok()?)?;
    let end = now.checked_add_signed(delta)?;
    // The model needs to construct the following calendar boundary as well.
    (end > now && end < Time::MAX_UTC - TimeDelta::days(32)).then_some(end)
}

fn rate(per_pod: Cu, count: u32) -> Cu {
    Cu(per_pod.0 * f64::from(count))
}

#[cfg(test)]
mod tests;
