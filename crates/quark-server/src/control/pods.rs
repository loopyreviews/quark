//! What the jobs and services controllers share: reading the cluster's pods, and stopping a pod
//! the store has ended (record its run in the ledger, archive its log, delete it, forget it).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use quark_kube::{ClusterError, ContainerState, PodObservation};
use quark_store::PodRow;

use crate::state::AppState;

/// How long a pod being stopped gets to exit before it is killed.
const STOP_GRACE_SECONDS: u32 = 10;

/// The cluster's managed pods, by name. Pod names are unique across namespaces because they start
/// with the workload's id.
#[derive(Clone, Debug, Default)]
pub struct Observed {
    pub pods: HashMap<String, PodObservation>,
}

impl Observed {
    pub fn get(&self, name: &str) -> Option<&PodObservation> {
        self.pods.get(name)
    }
}

/// Lists the cluster's pods. Read this before the store's pod rows: a row is always written
/// before its pod is created, so a pod listed here without a row really has none.
pub async fn observe(state: &AppState) -> Result<Observed, ClusterError> {
    let pods = state.cluster.list_pods(None).await?;
    crate::observability::observe_pods(state, &pods);
    Ok(Observed {
        pods: pods.into_iter().map(|p| (p.name.clone(), p)).collect(),
    })
}

/// When the pod's container started running, if it ever did.
pub fn ran_from(obs: &PodObservation) -> Option<DateTime<Utc>> {
    match &obs.state {
        ContainerState::Running { since } => since.or(obs.started_at),
        ContainerState::Terminated { started_at, .. } => *started_at,
        // A service's container between restarts still holds its place.
        ContainerState::Waiting { .. } if obs.restart_count > 0 => obs.started_at,
        _ => None,
    }
}

/// When the pod's container finished, if it has.
pub fn finished_at(obs: &PodObservation) -> Option<DateTime<Utc>> {
    match &obs.state {
        ContainerState::Terminated { finished_at, .. } => *finished_at,
        _ => None,
    }
}

/// The reason, when the pod is stuck because its image cannot be pulled.
pub fn pull_trouble(obs: &PodObservation) -> Option<String> {
    match &obs.state {
        ContainerState::Waiting { reason, message }
            if matches!(
                reason.as_str(),
                "ErrImagePull" | "ImagePullBackOff" | "InvalidImageName" | "ErrImageNeverPull"
            ) =>
        {
            Some(if message.is_empty() {
                reason.clone()
            } else {
                format!("{reason}: {message}")
            })
        }
        _ => None,
    }
}

/// Stops the pod of `row`: ends the row if it is not ended yet, records the run in the ledger up
/// to the end, archives the log, deletes the pod and forgets the row. Every step can be repeated,
/// so a stop cut short is finished by the next pass.
pub async fn stop(
    state: &AppState,
    row: &PodRow,
    obs: Option<&PodObservation>,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let end = match row.ended_at {
        Some(at) => at,
        None => {
            state.store.end_pod(&row.name, now).await?;
            now
        }
    };
    match obs {
        Some(obs) => {
            // A removed user's usage went with them; there is nothing to record it against.
            if !row.owner.is_empty() {
                super::ledger::record(state, row, obs, Some(end), now).await?;
            }
            if let Err(e) = crate::work::logs::archive(state, row, obs).await {
                tracing::warn!(pod = %row.name, error = %format!("{e:#}"), "cannot archive the log of a pod before deleting it");
            }
            match state
                .cluster
                .delete_pod(&row.namespace, &row.name, STOP_GRACE_SECONDS, false)
                .await
            {
                Ok(()) | Err(ClusterError::NotFound(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
        None => {
            // Gone without us: it ran until we last saw it.
            if let Some(uid) = &row.uid
                && !row.owner.is_empty()
            {
                state.store.close_interval_at_last_seen(uid).await?;
            }
        }
    }
    state.store.forget_pod(&row.name).await?;
    Ok(())
}

/// Deletes a managed pod that has no row: left over from a stop that was cut short after the row
/// was forgotten, or from a user who was removed.
pub async fn remove_orphan(state: &AppState, obs: &PodObservation) {
    if obs.deletion_timestamp.is_some() {
        return;
    }
    match state
        .cluster
        .delete_pod(&obs.namespace, &obs.name, STOP_GRACE_SECONDS, false)
        .await
    {
        Ok(()) | Err(ClusterError::NotFound(_)) => {
            tracing::info!(pod = %obs.name, namespace = %obs.namespace, "deleted a pod Quark no longer tracks");
        }
        Err(e) => {
            tracing::warn!(pod = %obs.name, error = %e, "cannot delete a pod Quark no longer tracks")
        }
    }
}
