//! Jobs and services as the API shows them.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use quark_kube::ContainerState;
use quark_model::{Cu, CuInfo, Job, Service, ids, labels};
use quark_store::{IntervalRow, JobRow, PodKind, ServiceRow};

use crate::control::ledger::interval_cu;
use crate::seams::RunningPod;
use crate::state::AppState;

/// A service's in-cluster address: its ClusterIP service's DNS name and port.
pub fn internal_address(row: &ServiceRow) -> String {
    format!(
        "{}.{}.svc.cluster.local:{}",
        row.id,
        ids::user_namespace(&row.owner),
        row.spec.port
    )
}

fn used(intervals: &[IntervalRow], now: DateTime<Utc>) -> f64 {
    intervals.iter().map(|i| interval_cu(i, now)).sum()
}

/// A service without its routes, nodes or usage, for admission.
pub fn service_bare(row: &ServiceRow) -> Service {
    Service {
        id: row.id.clone(),
        owner: row.owner.clone(),
        owner_avatar_url: row
            .owner_avatar
            .as_deref()
            .map(|v| quark_model::avatar_url(&row.owner, v)),
        spec: row.spec.clone(),
        state: row.state,
        reason: (!row.reason.is_empty()).then(|| row.reason.clone()),
        message: (!row.message.is_empty()).then(|| row.message.clone()),
        ready_replicas: row.ready_replicas,
        urls: Vec::new(),
        internal_address: internal_address(row),
        image: row.image.clone(),
        expires_at: if row.spec.persistent {
            None
        } else {
            row.expires_at
        },
        cu: CuInfo {
            rate: Cu(row.cu_rate),
            reserved: Cu::ZERO,
            used: Cu::ZERO,
        },
        nodes: Vec::new(),
        created_at: row.created_at,
        updated_at: row.updated_at,
        url: None,
    }
}

/// A service as the API shows it.
pub async fn service_view(state: &AppState, row: &ServiceRow) -> anyhow::Result<Service> {
    let now = state.now();
    let mut s = service_bare(row);
    s.urls = super::exposure::urls_of(state, &row.id).await?;
    for note in [
        super::exposure::no_port_message(state, &row.id).await?,
        super::exposure::publish_problem(state, &row.id).await?,
    ]
    .into_iter()
    .flatten()
    {
        s.message = Some(match s.message.take() {
            Some(m) => format!("{m} {note}"),
            None => note,
        });
    }
    let mut nodes: Vec<String> = state
        .store
        .pods_of(&row.id)
        .await?
        .into_iter()
        .filter(|p| p.ended_at.is_none())
        .map(|p| p.node)
        .collect();
    nodes.sort();
    nodes.dedup();
    s.nodes = nodes;
    let intervals = state.store.workload_intervals(&row.id).await?;
    s.cu.used = Cu(used(&intervals, now));
    if row.state.is_active()
        && let Some(end) = s.expires_at
        && end > now
    {
        s.cu.reserved = Cu(row.cu_rate * (end - now).num_milliseconds() as f64 / 3_600_000.0);
    }
    s.url = Some(format!(
        "{}/services/{}",
        state.config.base_url.as_str().trim_end_matches('/'),
        row.id
    ));
    Ok(s)
}

/// A job as the API shows it. `reveal` is false for someone else's job: its environment,
/// secrets, command and arguments are left out.
pub async fn job_view(state: &AppState, row: &JobRow, reveal: bool) -> anyhow::Result<Job> {
    let now = state.now();
    let spent = if row.cu_settled {
        row.cu_used
    } else if row.attempt == 0 {
        0.0
    } else {
        used(&state.store.workload_intervals(&row.id).await?, now)
    };
    let reserved = if row.state.is_active() {
        let full = row.cu_rate * row.max_runtime.secs() as f64 / 3600.0;
        (full - spent).max(0.0)
    } else {
        0.0
    };
    let mut job = row.to_job(spent, reserved);
    job.url = Some(format!(
        "{}/jobs/{}",
        state.config.base_url.as_str().trim_end_matches('/'),
        row.id
    ));
    if !reveal {
        redact(&mut job);
    }
    Ok(job)
}

/// Leaves out what only the owner and admins may see.
pub fn redact(job: &mut Job) {
    job.spec.env.clear();
    job.spec.secrets.clear();
    job.spec.command.clear();
    job.spec.args.clear();
}

/// Every running pod, for seam (b).
pub async fn running_pods(state: &AppState) -> anyhow::Result<Vec<RunningPod>> {
    let pods = state.cluster.list_pods(None).await?;
    let rows: HashMap<String, quark_store::PodRow> = state
        .store
        .all_pods()
        .await?
        .into_iter()
        .map(|r| (r.name.clone(), r))
        .collect();
    let mut specs: HashMap<String, (String, Option<String>, Option<quark_model::MetricsSpec>)> =
        HashMap::new();
    let mut out = Vec::new();
    for p in pods {
        if p.deletion_timestamp.is_some() || !matches!(p.state, ContainerState::Running { .. }) {
            continue;
        }
        let Some(row) = rows.get(&p.name) else {
            continue;
        };
        if row.ended_at.is_some() {
            continue;
        }
        if !specs.contains_key(&row.workload_id) {
            let found = match row.kind {
                PodKind::Job => state
                    .store
                    .job_by_id(&row.workload_id)
                    .await?
                    .map(|j| (j.spec.name, j.spec.pipeline, j.spec.metrics)),
                PodKind::Service => state
                    .store
                    .service_by_id(&row.workload_id)
                    .await?
                    .map(|s| (s.spec.name, s.spec.pipeline, s.spec.metrics)),
            };
            if let Some(f) = found {
                specs.insert(row.workload_id.clone(), f);
            }
        }
        let Some((name, pipeline, metrics)) = specs.get(&row.workload_id).cloned() else {
            continue;
        };
        out.push(RunningPod {
            workload_id: row.workload_id.clone(),
            kind: row.kind,
            owner: p
                .labels
                .get(labels::OWNER)
                .cloned()
                .unwrap_or_else(|| row.owner.clone()),
            name,
            pipeline,
            namespace: p.namespace.clone(),
            pod: p.name.clone(),
            node: p.node.clone(),
            address: p.pod_ip.clone(),
            labels: p.labels.clone(),
            metrics,
        });
    }
    Ok(out)
}
