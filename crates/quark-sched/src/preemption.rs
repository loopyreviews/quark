//! Preempt whole workloads. An exact search is necessary: one large victim can
//! make room where several smaller, lower-priority victims would be needed.

use std::{cmp::Reverse, collections::BTreeMap};

use quark_model::{Priority, Resources};

use crate::{
    Kind, Pod, Time,
    placement::{Room, Shape},
};

struct Candidate<'a> {
    id: &'a str,
    priority: Priority,
    started: Time,
    releases: Room,
}

/// Find the minimum number of victims. Within a cardinality the sorted
/// combination order implements the priority, recency and id tie breakers.
pub(crate) fn displace(
    shape: &Shape,
    pods: &[Pod],
    limits: &Room,
) -> Option<(Vec<String>, Vec<String>)> {
    let mut groups: BTreeMap<&str, Vec<&Pod>> = BTreeMap::new();
    for pod in pods {
        groups.entry(&pod.id).or_default().push(pod);
    }
    let mut candidates = Vec::new();
    for (id, group) in groups {
        if !group
            .iter()
            .all(|p| p.kind == Kind::Job && p.preemptible && p.priority < Priority::Urgent)
        {
            continue;
        }
        let mut releases = Room::new();
        for p in &group {
            if limits.get(&p.node).is_some_and(|r| shape.unit.fits_in(r)) {
                let total = releases.entry(p.node.clone()).or_default();
                *total = total.saturating_add(&p.resources);
            }
        }
        if !releases.is_empty() {
            candidates.push(Candidate {
                id,
                priority: group[0].priority,
                started: group[0].started_at,
                releases,
            });
        }
    }
    candidates.sort_by_key(|c| (c.priority, Reverse(c.started), c.id));
    let available = |ids: &[&str]| {
        let mut room = shape.room(pods, None, ids);
        cap(&mut room, limits);
        room
    };
    let all: Vec<_> = candidates.iter().map(|c| c.id).collect();
    if !shape.fits(&available(&all)) {
        return None;
    }

    // Even if all freed resources could be pooled, each missing dimension
    // needs at least this many victims. Skip smaller cardinalities entirely.
    let mut largest = Resources::ZERO;
    for c in &candidates {
        let freed = c
            .releases
            .values()
            .fold(Resources::ZERO, |sum, r| sum.saturating_add(r));
        largest.cpu = largest.cpu.max(freed.cpu);
        largest.memory = largest.memory.max(freed.memory);
        largest.gpu = largest.gpu.max(freed.gpu);
    }
    let total = available(&[])
        .values()
        .fold(Resources::ZERO, |sum, r| sum.saturating_add(r));
    let need = shape.unit.times(shape.count).saturating_sub(&total);
    let minimum = need
        .cpu
        .0
        .div_ceil(largest.cpu.0.max(1))
        .max(need.gpu.div_ceil(largest.gpu.max(1)))
        .max(
            need.memory
                .0
                .div_ceil(largest.memory.0.max(1))
                .min(u64::from(u32::MAX)) as u32,
        );

    // Explicit stack avoids recursion proportional to the number of pods.
    // Identical releases are interchangeable, so only take them in rank order.
    let previous: Vec<_> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| {
            candidates[..i]
                .iter()
                .rposition(|earlier| earlier.releases == c.releases)
        })
        .collect();
    for size in minimum.max(1) as usize..=candidates.len() {
        let mut indices: Vec<usize> = Vec::new();
        let mut next = 0;
        loop {
            if indices.len() == size {
                let ids: Vec<_> = indices.iter().map(|&i| candidates[i].id).collect();
                if let Some(nodes) = shape.place(available(&ids), None) {
                    return Some((nodes, ids.into_iter().map(str::to_owned).collect()));
                }
            } else if next + size - indices.len() <= candidates.len() {
                if previous[next].is_none_or(|i| indices.binary_search(&i).is_ok()) {
                    indices.push(next);
                }
                next += 1;
                continue;
            }
            let Some(index) = indices.pop() else { break };
            next = index + 1;
        }
    }
    None
}

/// Intersect free space with what earlier jobs can safely spare.
pub(crate) fn cap(room: &mut Room, limits: &Room) {
    for (node, r) in room {
        if let Some(limit) = limits.get(node) {
            r.cpu = r.cpu.min(limit.cpu);
            r.memory = r.memory.min(limit.memory);
            r.gpu = r.gpu.min(limit.gpu);
        }
    }
}
