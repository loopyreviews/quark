//! The scheduler's view of the platform at one instant, built from the store alone.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use quark_model::cu::{Window, WindowKind};
use quark_model::{Cu, JobState, Node};
use quark_sched::{Interval, Kind, Owner, Pod, Snapshot};
use quark_store::{JobRow, NodeRow, PodKind, PodRow, UserRow};

use crate::state::AppState;

/// A snapshot and the rows it was built from.
pub struct World {
    pub snap: Snapshot,
    /// Unfinished jobs, in queue order.
    pub jobs: Vec<JobRow>,
    /// Pod rows that are not ended.
    pub pods: Vec<PodRow>,
    /// Nodes that have not left.
    pub nodes: Vec<NodeRow>,
    /// Active users by id.
    pub users: HashMap<String, UserRow>,
}

impl World {
    /// The name the cluster knows node `name` by, for pinning a pod to it.
    pub fn host_of(&self, name: &str) -> String {
        self.nodes
            .iter()
            .find(|n| n.name == name)
            .and_then(|n| n.labels.get("kubernetes.io/hostname").cloned())
            .unwrap_or_else(|| name.to_string())
    }
}

/// The node as the scheduler sees it: the admin's reserve or the platform default, and cordoned
/// nodes not schedulable.
pub fn node_of(row: &NodeRow, default_reserve: quark_model::Resources) -> Node {
    Node {
        name: row.name.clone(),
        ready: row.ready,
        schedulable: row.schedulable && !row.cordoned,
        pool: row.pool.clone(),
        runtimes: row.runtimes.clone(),
        capacity: row.capacity,
        allocatable: row.allocatable,
        reserve: row.reserve.unwrap_or(default_reserve),
        other: row.other,
        allocated: Default::default(),
        free: Default::default(),
        capacity_rate: Cu::ZERO,
        rate: Cu::ZERO,
        usage: None,
        workloads: 0,
        labels: row.labels.clone(),
        info: row.info.clone(),
        first_seen_at: row.first_seen_at,
        last_seen_at: row.last_seen_at,
    }
}

/// The start of the earliest window usage is counted in now.
pub fn ledger_from(now: DateTime<Utc>) -> DateTime<Utc> {
    Window::containing(WindowKind::Week, now)
        .start
        .min(Window::containing(WindowKind::Month, now).start)
}

/// Builds the world now.
pub async fn world(state: &AppState) -> anyhow::Result<World> {
    let now = state.now();
    let settings = (*state.settings()).clone();

    let nodes: Vec<NodeRow> = state
        .store
        .nodes()
        .await?
        .into_iter()
        .filter(|n| n.gone_at.is_none())
        .collect();
    let jobs = state.store.unfinished_jobs().await?;
    let pods: Vec<PodRow> = state
        .store
        .all_pods()
        .await?
        .into_iter()
        .filter(|p| p.ended_at.is_none())
        .collect();
    let users: HashMap<String, UserRow> = state
        .store
        .active_users()
        .await?
        .into_iter()
        .map(|u| (u.id.clone(), u))
        .collect();

    let started: HashMap<&str, DateTime<Utc>> = jobs
        .iter()
        .filter_map(|j| Some((j.id.as_str(), j.started_at?)))
        .collect();
    let snap_pods = pods
        .iter()
        .map(|p| Pod {
            id: p.workload_id.clone(),
            kind: match p.kind {
                PodKind::Job => Kind::Job,
                PodKind::Service => Kind::Service,
            },
            owner: p.owner.clone(),
            node: p.node.clone(),
            resources: p.resources,
            rate: Cu(p.cu_rate),
            priority: p.priority,
            preemptible: p.preemptible,
            started_at: started
                .get(p.workload_id.as_str())
                .copied()
                .unwrap_or(p.admitted_at),
            deadline: p.deadline_at,
        })
        .collect();

    // Dependencies outside the unfinished set. One that no longer exists was a finished job
    // someone deleted; it can no longer succeed, so count it as cancelled.
    let unfinished: std::collections::HashSet<&str> = jobs.iter().map(|j| j.id.as_str()).collect();
    let wanted: Vec<String> = jobs
        .iter()
        .flat_map(|j| j.spec.after.iter())
        .filter(|a| !unfinished.contains(a.as_str()))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let known: BTreeMap<String, JobState> =
        state.store.job_states(&wanted).await?.into_iter().collect();
    let dependencies = wanted
        .into_iter()
        .map(|id| {
            let s = known.get(&id).copied().unwrap_or(JobState::Cancelled);
            (id, s)
        })
        .collect();

    let mut owners = BTreeMap::new();
    let intervals = state
        .store
        .intervals_overlapping(ledger_from(now), now)
        .await?;
    for u in users.values() {
        let ledger = intervals
            .iter()
            .filter(|i| i.user_id == u.id)
            .map(|i| Interval {
                rate: Cu(i.cu_rate),
                start: i.started_at,
                end: i.ended_at,
            })
            .collect();
        owners.insert(
            u.username.clone(),
            Owner {
                policy: state.policy_of(u),
                ledger,
            },
        );
    }

    let mut volume_nodes: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for v in state.store.volumes(None).await? {
        if let Some(node) = v.node {
            volume_nodes
                .entry(v.owner)
                .or_default()
                .insert(v.name, node);
        }
    }

    let reserve = settings.defaults.node_reserve;
    let snap = Snapshot {
        now,
        nodes: nodes.iter().map(|n| node_of(n, reserve)).collect(),
        pods: snap_pods,
        jobs: jobs.iter().map(|j| j.to_job(j.cu_used, 0.0)).collect(),
        dependencies,
        owners,
        volume_nodes,
        settings,
    };
    Ok(World {
        snap,
        jobs,
        pods,
        nodes,
        users,
    })
}
