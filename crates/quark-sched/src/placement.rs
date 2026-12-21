use std::collections::{BTreeMap, BTreeSet};

use quark_model::{
    Capacity, Cu, Job, Node, Resources, Runtime, ServiceSpec, VolumeMount, Window, WindowKind,
};

use crate::{Kind, Pod, Snapshot, Time, usage_in_window};

pub(crate) type Room = BTreeMap<String, Resources>;

fn usable(node: &Node) -> Resources {
    node.allocatable
        .saturating_sub(&node.reserve)
        .saturating_sub(&node.other)
}

/// Refresh derived node fields from admitted pods. Draining nodes still show
/// their physical headroom, but cannot contribute free room to the cluster.
pub fn node_view(node: &Node, snapshot: &Snapshot) -> Node {
    let mut view = node.clone();
    view.allocated = Resources::ZERO;
    view.rate = Cu::ZERO;
    let mut ids = BTreeSet::new();
    for pod in snapshot.pods.iter().filter(|p| p.node == node.name) {
        view.allocated = view.allocated.saturating_add(&pod.resources);
        view.rate += pod.rate;
        ids.insert(&pod.id);
    }
    view.workloads = ids.len() as u32;
    view.free = usable(node).saturating_sub(&view.allocated);
    view.capacity_rate = snapshot.settings.cu.rate(&usable(node));
    view
}

/// Platform totals. Largest free is one real node's vector, selected by rate,
/// then CPU, memory and GPUs. Taking independent maxima could invent a machine.
pub fn capacity(snapshot: &Snapshot) -> Capacity {
    let used = |kind| {
        let w = Window::containing(kind, snapshot.now);
        snapshot
            .owners
            .values()
            .map(|o| usage_in_window(&o.ledger, w, snapshot.now))
            .sum()
    };
    let mut out = Capacity {
        nodes: snapshot.nodes.len() as u32,
        nodes_ready: snapshot.nodes.iter().filter(|n| n.ready).count() as u32,
        schedulable: Resources::ZERO,
        allocated: Resources::ZERO,
        free: Resources::ZERO,
        largest_free: Resources::ZERO,
        capacity_rate: Cu::ZERO,
        rate: Cu::ZERO,
        running_jobs: 0,
        queued_jobs: snapshot
            .jobs
            .iter()
            .filter(|j| j.state == quark_model::JobState::Queued)
            .count() as u32,
        services: 0,
        week_used: used(WindowKind::Week),
        month_used: used(WindowKind::Month),
    };
    let mut ids = BTreeSet::new();
    for p in &snapshot.pods {
        out.allocated = out.allocated.saturating_add(&p.resources);
        out.rate += p.rate;
        if ids.insert(&p.id) {
            match p.kind {
                Kind::Job => out.running_jobs += 1,
                Kind::Service => out.services += 1,
            }
        }
    }
    let rank = |r: Resources| (snapshot.settings.cu.rate(&r), r.cpu, r.memory, r.gpu);
    for node in snapshot.nodes.iter().filter(|n| n.ready && n.schedulable) {
        let view = node_view(node, snapshot);
        out.schedulable = out.schedulable.saturating_add(&usable(node));
        out.capacity_rate += view.capacity_rate;
        out.free = out.free.saturating_add(&view.free);
        if rank(view.free) > rank(out.largest_free) {
            out.largest_free = view.free;
        }
    }
    out
}

/// Identical workers make placement exact: a node has an integral number of
/// slots, and filling any slot cannot reduce the slot count on another node.
pub(crate) struct Shape {
    pub kind: Kind,
    pub unit: Resources,
    pub count: u32,
    pub idle: Room,
}

impl Shape {
    pub fn job(job: &Job, snapshot: &Snapshot) -> Self {
        let s = &job.spec;
        Self {
            kind: Kind::Job,
            unit: s.resources,
            count: s.workers,
            idle: eligible(
                snapshot, &job.owner, s.runtime, &s.pool, &s.node, &s.volumes,
            ),
        }
    }

    pub fn service(spec: &ServiceSpec, owner: &str, count: u32, snapshot: &Snapshot) -> Self {
        Self {
            kind: Kind::Service,
            unit: spec.resources,
            count,
            idle: eligible(
                snapshot,
                owner,
                Runtime::Container,
                &spec.pool,
                &spec.node,
                &spec.volumes,
            ),
        }
    }

    /// None means right now: even overdue pods occupy space until actually removed.
    pub fn room(&self, pods: &[Pod], at: Option<Time>, victims: &[&str]) -> Room {
        let mut room = self.idle.clone();
        for pod in pods {
            if at.zip(pod.deadline).is_some_and(|(time, end)| end <= time)
                || victims.contains(&pod.id.as_str())
            {
                continue;
            }
            if let Some(free) = room.get_mut(&pod.node) {
                *free = free.saturating_sub(&pod.resources);
            }
        }
        room
    }

    pub fn slots(&self, r: Resources) -> u32 {
        if self.unit.cpu.is_zero() || self.unit.memory.is_zero() {
            return 0;
        }
        let cpu = r.cpu.0 / self.unit.cpu.0;
        let memory = (r.memory.0 / self.unit.memory.0).min(u64::from(u32::MAX)) as u32;
        let gpu = r.gpu.checked_div(self.unit.gpu).unwrap_or(u32::MAX);
        cpu.min(memory).min(gpu)
    }

    pub fn fits(&self, room: &Room) -> bool {
        self.count > 0
            && room
                .values()
                .map(|&r| self.slots(r))
                .fold(0u32, u32::saturating_add)
                >= self.count
    }

    /// A spread map tracks replicas of the same service, including older ones.
    pub fn place(
        &self,
        mut room: Room,
        mut spread: Option<BTreeMap<String, u32>>,
    ) -> Option<Vec<String>> {
        if !self.fits(&room) {
            return None;
        }
        let mut nodes = Vec::new();
        for _ in 0..self.count {
            let (node, free) = room
                .iter_mut()
                .filter(|(_, r)| self.unit.fits_in(r))
                .min_by_key(|(n, r)| {
                    let replicas = spread
                        .as_ref()
                        .and_then(|m| m.get(*n))
                        .copied()
                        .unwrap_or(0);
                    (replicas, self.slots(**r), r.gpu, r.cpu, r.memory)
                })?;
            *free = free.saturating_sub(&self.unit);
            if let Some(counts) = &mut spread {
                *counts.entry(node.clone()).or_default() += 1;
            }
            nodes.push(node.clone());
        }
        Some(nodes)
    }
}

fn eligible(
    snapshot: &Snapshot,
    owner: &str,
    runtime: Runtime,
    pool: &Option<String>,
    pin: &Option<String>,
    volumes: &[VolumeMount],
) -> Room {
    let Some(account) = snapshot.owners.get(owner) else {
        return Room::new();
    };
    let bound = snapshot.volume_nodes.get(owner);
    snapshot
        .nodes
        .iter()
        .filter(|n| {
            n.ready
                && n.schedulable
                && n.runtimes.contains(&runtime)
                && account.policy.allows_pool(&n.pool)
                && pool.as_ref().is_none_or(|p| *p == n.pool)
                && pin.as_ref().is_none_or(|p| *p == n.name)
                && volumes.iter().all(|v| {
                    bound
                        .and_then(|m| m.get(&v.name))
                        .is_none_or(|p| *p == n.name)
                })
        })
        .map(|n| (n.name.clone(), usable(n)))
        .collect()
}
