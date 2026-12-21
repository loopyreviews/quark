//! The services controller: keeps each service's replicas on nodes `quark-sched` chooses, with a
//! ClusterIP service in front.
//!
//! - State comes from readiness: `deploying` until the first replica is ready, then `running`
//!   when all are and `degraded` when some are not. Replicas lost with their node are replaced.
//! - A change that rolls (image, resources, environment, restart) bumps the generation; replicas
//!   are replaced one at a time, with one extra replica (surge) when there is room and in place
//!   when there is not.
//! - `stop` takes the replicas to zero; `start` brings them back.
//! - A temporary service expires at its `ttl`: its replicas stop and the record stays, `expired`.
//! - A service whose owner has used up their compute units is `suspended`, and resumes when they
//!   have room again.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};
use quark_kube::ClusterError;
use quark_model::cu::WindowKind;
use quark_model::{ServiceState, ids, job::reason, labels};
use quark_store::{Desired, NewPod, PodKind, PodRow, ServiceRow};

use super::pods::{self, Observed};
use crate::seams::WorkloadEnded;
use crate::state::AppState;
use crate::work::podplan::{self, PrepareError};
use crate::work::{snapshot, views};

/// One pass.
pub async fn pass(state: &AppState) -> anyhow::Result<()> {
    let observed = pods::observe(state).await?;
    let rows = state.store.all_pods().await?;
    let services = state.store.tended_services().await?;
    let live_nodes: HashSet<String> = state
        .store
        .nodes()
        .await?
        .into_iter()
        .filter(|n| n.gone_at.is_none())
        .map(|n| n.name)
        .collect();
    let now = state.now();

    for row in rows
        .iter()
        .filter(|r| r.kind == PodKind::Service && r.ended_at.is_some())
    {
        if let Err(e) = pods::stop(state, row, observed.get(&row.name), now).await {
            tracing::debug!(pod = %row.name, error = %format!("{e:#}"), "cannot stop a pod yet");
        }
    }

    let mut failed = None;
    for svc in &services {
        let mine: Vec<PodRow> = rows
            .iter()
            .filter(|r| r.workload_id == svc.id && r.ended_at.is_none())
            .cloned()
            .collect();
        if let Err(e) = reconcile(state, svc, mine, &observed, &live_nodes, now).await {
            tracing::debug!(service = %svc.id, error = %format!("{e:#}"), "cannot reconcile a service yet");
            failed = Some(e);
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

async fn reconcile(
    state: &AppState,
    svc: &ServiceRow,
    mut mine: Vec<PodRow>,
    observed: &Observed,
    live_nodes: &HashSet<String>,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let ns = ids::user_namespace(&svc.owner);

    if svc.deleted_at.is_some() {
        for row in &mine {
            pods::stop(state, row, observed.get(&row.name), now).await?;
        }
        remove_cluster_objects(state, svc).await;
        return Ok(());
    }

    // What the pods are doing; replace what is lost, saying why.
    let mut lost: Vec<(String, String)> = Vec::new();
    for row in &mut mine {
        let node_gone = !live_nodes.contains(&row.node);
        match observed.get(&row.name) {
            Some(obs) => {
                if row.uid.as_deref() != Some(obs.uid.as_str()) || row.ready != obs.ready {
                    state
                        .store
                        .observe_pod(&row.name, &obs.uid, obs.ready)
                        .await?;
                    // Judge the rollout below by what was just seen, not by the old row.
                    row.uid = Some(obs.uid.clone());
                    row.ready = obs.ready;
                }
                let on = obs.node.as_deref().unwrap_or(&row.node);
                if !live_nodes.contains(on) {
                    let why = format!(
                        "Replica {} was lost with its node {on}; replacing it.",
                        row.index
                    );
                    lost.push((row.name.clone(), why));
                } else if obs.phase == "Failed" {
                    let why = format!("Replica {} failed; replacing it.", row.index);
                    lost.push((row.name.clone(), why));
                }
            }
            None if node_gone => {
                let why = format!(
                    "Replica {} was lost with its node {}; replacing it.",
                    row.index, row.node
                );
                lost.push((row.name.clone(), why));
            }
            None if row.uid.is_some() => {
                let why = format!(
                    "Replica {} disappeared from the cluster; replacing it.",
                    row.index
                );
                lost.push((row.name.clone(), why));
            }
            None => {}
        }
    }
    for (name, why) in &lost {
        if let Some(row) = mine.iter().find(|r| &r.name == name) {
            state
                .store
                .add_event(&svc.id, now, "replica_lost", why)
                .await?;
            pods::stop(state, row, observed.get(&row.name), now).await?;
        }
    }
    mine.retain(|r| !lost.iter().any(|(n, _)| n == &r.name));

    // Expiry.
    if svc.expires_at.is_some_and(|t| t <= now) && !svc.spec.persistent {
        if svc.state != ServiceState::Expired {
            state
                .store
                .set_service_desired(&svc.id, Desired::Stopped, false, now)
                .await?;
            stop_all(state, &mine, observed, now).await?;
            let message = "The service reached the end of its lifetime and was stopped.";
            set_state(
                state,
                svc,
                ServiceState::Expired,
                "expired",
                message,
                0,
                now,
            )
            .await?;
            state
                .store
                .add_event(&svc.id, now, "expired", message)
                .await?;
            state.seams.workload_ended(state, &ended(svc, "expired"));
        } else {
            stop_all(state, &mine, observed, now).await?;
        }
        return Ok(());
    }

    if svc.desired == Desired::Stopped {
        stop_all(state, &mine, observed, now).await?;
        if !matches!(svc.state, ServiceState::Stopped | ServiceState::Expired) {
            set_state(
                state,
                svc,
                ServiceState::Stopped,
                "stopped",
                "The service is stopped.",
                0,
                now,
            )
            .await?;
        }
        return Ok(());
    }

    // Suspension, and placing replicas, look at the same snapshot under the admission lock.
    let replicas = svc.spec.replicas;
    let current = svc.generation;
    let mut admission_problem: Option<(String, String)> = None;
    {
        let _admission = state.admission.lock().await;
        let world = snapshot::world(state).await?;
        let out_of_units = [WindowKind::Week, WindowKind::Month].into_iter().any(|k| {
            quark_sched::window_usage(&svc.owner, k, &world.snap)
                .is_some_and(|w| w.limit.is_some_and(|l| w.used.0 >= l.0))
        });
        if out_of_units {
            drop(_admission);
            stop_all(state, &mine, observed, now).await?;
            if svc.state != ServiceState::Suspended {
                let message = "The owner has used all their compute units for now; the service resumes when they have room.";
                set_state(
                    state,
                    svc,
                    ServiceState::Suspended,
                    reason::QUOTA,
                    message,
                    0,
                    now,
                )
                .await?;
                state
                    .store
                    .add_event(&svc.id, now, "suspended", message)
                    .await?;
            }
            return Ok(());
        }

        let model = views::service_bare(svc);
        let new: Vec<&PodRow> = mine.iter().filter(|r| r.generation == current).collect();
        let old: Vec<&PodRow> = mine.iter().filter(|r| r.generation < current).collect();
        let present = (new.len() + old.len()) as u32;
        let new_ready = new.iter().filter(|r| r.ready).count();

        let mut place: Vec<String> = Vec::new();
        let mut retire: Option<String> = None;
        if present < replicas {
            match quark_sched::admit_scale_up(&model, &world.snap) {
                Ok(nodes) => place = nodes,
                Err(e) => admission_problem = Some((e.reason().to_string(), e.to_string())),
            }
        } else if !old.is_empty() {
            if new_ready < new.len() {
                // A new replica is still starting: one at a time.
            } else if present > replicas {
                retire = old.iter().max_by_key(|r| r.index).map(|r| r.name.clone());
            } else {
                match quark_sched::admit_rollout(&model, &world.snap) {
                    Ok(node) => place = vec![node],
                    // No room for an extra replica: replace one in place.
                    Err(_) => retire = old.iter().max_by_key(|r| r.index).map(|r| r.name.clone()),
                }
            }
        } else if present > replicas {
            let mut extra: Vec<&&PodRow> = new.iter().collect();
            extra.sort_by_key(|r| std::cmp::Reverse(r.index));
            for r in extra.into_iter().take((present - replicas) as usize) {
                state.store.end_pod(&r.name, now).await?;
            }
        }

        if !place.is_empty() {
            let used: HashSet<u32> = state
                .store
                .pods_of(&svc.id)
                .await?
                .iter()
                .filter(|r| r.generation == current)
                .map(|r| r.index)
                .collect();
            let mut free = (0..).filter(|i| !used.contains(i));
            let per_replica = svc.cu_rate / f64::from(replicas.max(1));
            let rows: Vec<NewPod> = place
                .iter()
                .filter_map(|node| {
                    let index = free.next()?;
                    Some(NewPod {
                        name: format!("{}-{current}-{index}", svc.id),
                        workload_id: svc.id.clone(),
                        kind: PodKind::Service,
                        user_id: svc.user_id.clone(),
                        namespace: ns.clone(),
                        generation: current,
                        index,
                        node: node.clone(),
                        resources: svc.spec.resources,
                        cu_rate: per_replica,
                        priority: Default::default(),
                        preemptible: false,
                        admitted_at: now,
                        deadline_at: if svc.spec.persistent {
                            None
                        } else {
                            svc.expires_at
                        },
                    })
                })
                .collect();
            state.store.insert_pods(&rows).await?;
        }
        if let Some(name) = retire {
            state.store.end_pod(&name, now).await?;
        }
    }
    state.wake.ledger.notify_one();

    // Stop what was retired, create what was placed.
    let rows = state.store.pods_of(&svc.id).await?;
    for row in rows.iter().filter(|r| r.ended_at.is_some()) {
        pods::stop(state, row, observed.get(&row.name), now).await?;
    }
    let live: Vec<&PodRow> = rows.iter().filter(|r| r.ended_at.is_none()).collect();
    let to_create: Vec<&PodRow> = live.iter().copied().filter(|r| r.uid.is_none()).collect();
    if !to_create.is_empty() {
        match create_pods(state, svc, &to_create).await {
            Ok(()) => {}
            Err(PrepareError::Cluster(ClusterError::Unavailable(m))) => {
                anyhow::bail!("the cluster is unavailable: {m}")
            }
            Err(PrepareError::Cluster(e)) => {
                admission_problem = Some((
                    reason::CLUSTER_ERROR.into(),
                    format!("The cluster refused the service's pods: {e}"),
                ));
            }
            Err(PrepareError::Missing(m)) => {
                admission_problem = Some((reason::CLUSTER_ERROR.into(), m));
            }
            Err(PrepareError::Other(e)) => return Err(e),
        }
    }

    // State from readiness.
    let ready = live.iter().filter(|r| r.ready).count() as u32;
    let (st, why, message) = if ready >= replicas {
        (ServiceState::Running, String::new(), String::new())
    } else if let Some((code, m)) = admission_problem {
        let st = if ready == 0 && svc.state == ServiceState::Suspended && code == reason::QUOTA {
            // Still out of units: it stays suspended rather than looking like a new deploy.
            ServiceState::Suspended
        } else if ready == 0 && svc.started_at.is_none() {
            ServiceState::Deploying
        } else {
            ServiceState::Degraded
        };
        (st, code, m)
    } else if ready == 0 && svc.started_at.is_none() {
        (
            ServiceState::Deploying,
            reason::PENDING.to_string(),
            "Its replicas are starting.".to_string(),
        )
    } else {
        (
            ServiceState::Degraded,
            "replicas".to_string(),
            format!("{ready} of {replicas} replicas are ready."),
        )
    };
    set_state(state, svc, st, &why, &message, ready, now).await?;
    Ok(())
}

async fn stop_all(
    state: &AppState,
    rows: &[PodRow],
    observed: &Observed,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    for row in rows {
        pods::stop(state, row, observed.get(&row.name), now).await?;
    }
    Ok(())
}

async fn set_state(
    state: &AppState,
    svc: &ServiceRow,
    st: ServiceState,
    why: &str,
    message: &str,
    ready: u32,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    if state
        .store
        .set_service_state(&svc.id, st, why, message, ready, now)
        .await?
    {
        if st != svc.state {
            let text = if message.is_empty() {
                format!("The service is {}.", st.as_str())
            } else {
                message.to_string()
            };
            state
                .store
                .add_event(&svc.id, now, st.as_str(), &text)
                .await?;
        }
        state
            .hub
            .changed("services", Some(&svc.id), Some(&svc.owner));
    }
    Ok(())
}

async fn create_pods(
    state: &AppState,
    svc: &ServiceRow,
    rows: &[&PodRow],
) -> Result<(), PrepareError> {
    let Some(owner) = state.store.user_by_id(&svc.user_id).await? else {
        return Err(PrepareError::Missing(
            "The service's owner no longer exists.".into(),
        ));
    };
    // A password-protected service's password secret is the gateway's to read, not the pods'.
    let prepared = podplan::prepare(
        state,
        &owner,
        &svc.id,
        Some((&svc.spec.image, &svc.image)),
        &svc.spec.secrets,
        &svc.spec.volumes,
    )
    .await?;
    let ns = ids::user_namespace(&owner.username);
    let selector = BTreeMap::from([(labels::ID.to_string(), svc.id.clone())]);
    state
        .cluster
        .apply_service(&ns, &svc.id, &selector, svc.spec.port, false)
        .await?;
    let nodes = state.store.nodes().await?;
    for row in rows {
        let host = nodes
            .iter()
            .find(|n| n.name == row.node)
            .and_then(|n| n.labels.get("kubernetes.io/hostname").cloned())
            .unwrap_or_else(|| row.node.clone());
        let plan = podplan::service_pod(state, svc, row, host, &prepared);
        match state.cluster.create_pod(&plan).await {
            Ok(_) | Err(ClusterError::AlreadyExists(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Deletes the ClusterIP service and the workload secret of a removed service.
pub(crate) async fn remove_cluster_objects(state: &AppState, svc: &ServiceRow) {
    let ns = ids::user_namespace(&svc.owner);
    for r in [
        state.cluster.delete_service(&ns, &svc.id).await,
        state
            .cluster
            .delete_secret(&ns, &podplan::secret_name(&svc.id))
            .await,
    ] {
        match r {
            Ok(()) | Err(ClusterError::NotFound(_)) => {}
            Err(e) => {
                tracing::debug!(service = %svc.id, error = %e, "cannot remove a service's cluster objects yet")
            }
        }
    }
}

fn ended(svc: &ServiceRow, st: &str) -> WorkloadEnded {
    WorkloadEnded {
        id: svc.id.clone(),
        kind: PodKind::Service,
        owner: svc.owner.clone(),
        name: svc.spec.name.clone(),
        pipeline: svc.spec.pipeline.clone(),
        state: st.to_string(),
        reason: Some(st.to_string()),
    }
}
