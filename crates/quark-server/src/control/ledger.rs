//! The ledger controller: one usage interval per pod run, at the rate fixed when the pod was
//! admitted.
//!
//! An interval opens when the pod is first seen running, from the time its container started. It
//! is heartbeaten while the pod runs. A job's pod closes when its container ends, at the time it
//! ended; a service's pod holds its place until the pod is gone, so it closes when Quark deletes
//! it. A pod that disappears without Quark deleting it (its node died, or the server was down)
//! closes at its last heartbeat. Accounting never uses sampled usage.
//!
//! The pass also settles finished jobs: once a job has no pods and no open intervals, the sum of
//! its intervals becomes its `cu_used`.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use quark_kube::PodObservation;
use quark_store::{IntervalRow, NewInterval, PodKind, PodRow};

use super::pods;
use crate::state::AppState;

/// Compute units of a closed or open interval through `now`.
pub fn interval_cu(i: &IntervalRow, now: DateTime<Utc>) -> f64 {
    let end = i.ended_at.unwrap_or(now).max(i.started_at);
    i.cu_rate * (end - i.started_at).num_milliseconds() as f64 / 3_600_000.0
}

/// Records what `obs` shows about the run of `row`'s pod: opens its interval if it has started,
/// closes it if a job's container has ended, and closes it at `end` if Quark is stopping it.
pub async fn record(
    state: &AppState,
    row: &PodRow,
    obs: &PodObservation,
    end: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let Some(start) = pods::ran_from(obs) else {
        return Ok(());
    };
    let finished = match row.kind {
        PodKind::Job => pods::finished_at(obs),
        PodKind::Service => None,
    };
    state
        .store
        .open_interval(&NewInterval {
            pod_uid: obs.uid.clone(),
            user_id: row.user_id.clone(),
            kind: row.kind,
            workload_id: row.workload_id.clone(),
            node: row.node.clone(),
            resources: row.resources,
            cu_rate: row.cu_rate,
            started_at: start,
            ended_at: None,
            // A pod being stopped was last seen when it was ended, not when this runs.
            seen_at: end.unwrap_or(now),
        })
        .await?;
    if let Some(at) = finished {
        state.store.close_interval(&obs.uid, at).await?;
    }
    if let Some(at) = end {
        state.store.close_interval(&obs.uid, at).await?;
    }
    Ok(())
}

/// One pass of the ledger.
pub async fn pass(state: &AppState) -> anyhow::Result<()> {
    let observed = pods::observe(state).await?;
    let rows = state.store.all_pods().await?;
    let now = state.now();

    let mut seen = Vec::new();
    for row in &rows {
        let Some(obs) = observed.get(&row.name) else {
            continue;
        };
        if obs.labels.get(quark_model::labels::ID) != Some(&row.workload_id) {
            continue;
        }
        record(state, row, obs, None, now).await?;
        if pods::ran_from(obs).is_some() {
            seen.push(obs.uid.clone());
        }
    }
    state.store.heartbeat_intervals(&seen, now).await?;

    // Pods that went away without being stopped by Quark ran until they were last seen.
    let present: HashSet<&str> = observed.pods.values().map(|p| p.uid.as_str()).collect();
    for open in state.store.open_intervals().await? {
        if !present.contains(open.pod_uid.as_str()) {
            state
                .store
                .close_interval_at_last_seen(&open.pod_uid)
                .await?;
        }
    }

    settle(state, &rows).await
}

/// Settles every finished job that has no pods left and no open intervals.
async fn settle(state: &AppState, rows: &[PodRow]) -> anyhow::Result<()> {
    let now = state.now();
    for job in state.store.finished_jobs_pending().await? {
        if rows.iter().any(|r| r.workload_id == job.id) {
            continue;
        }
        if !job.cu_settled {
            let intervals = state.store.workload_intervals(&job.id).await?;
            if intervals.iter().any(|i| i.ended_at.is_none()) {
                continue;
            }
            let used: f64 = intervals.iter().map(|i| interval_cu(i, now)).sum();
            state.store.settle_job(&job.id, used).await?;
        }
        // A job removed while it ran (a replaced pipeline, a removed user) goes once settled.
        // Its intervals stay: usage history outlives the job.
        if job.discard {
            state.store.delete_job(&job.id).await?;
            crate::work::logs::forget(state, &job.id).await;
        }
        state.hub.changed("jobs", Some(&job.id), Some(&job.owner));
    }
    Ok(())
}
