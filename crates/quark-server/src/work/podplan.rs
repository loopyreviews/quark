//! Pod plans. Quark builds every pod itself from a job's or service's spec: nothing a user sends is
//! passed to the cluster as Kubernetes fields, and the runtime class, host paths, privileges and
//! host networking are never theirs to choose.
//!
//! Before a workload's pods are created, [`prepare`] makes what they need in the owner's
//! namespace: the namespace, the image pull secret, one secret holding the workload's secret
//! values, and its volumes. Every step can be repeated.

use std::collections::BTreeMap;

use quark_kube::{ClusterError, PodPlan, ReadinessProbe, RestartPolicy, SecretEnv};
use quark_model::{
    DurationSecs, JobSpec, Runtime, SecretRef, ServiceSpec, VolumeMount, env, ids, labels,
};
use quark_store::{JobRow, PodRow, ServiceRow, UserRow};

use crate::seams;
use crate::state::AppState;

/// The image pull secret's name in every user namespace.
pub const PULL_SECRET: &str = "quark-pull";
/// The port of the headless service that lets a multi-worker job's workers find each other.
pub const RENDEZVOUS_PORT: u16 = 29500;
/// How much longer than `max_runtime` the cluster lets a job's pod live. The jobs controller ends
/// the job at its deadline; this is the backstop for when the controller is not running, with
/// room for pulling the image.
const DEADLINE_SLACK_SECONDS: u64 = 300;
/// The keys of the workload secret are the environment variable names; the secret is
/// `<workload id>-secrets`.
pub fn secret_name(workload_id: &str) -> String {
    format!("{workload_id}-secrets")
}

/// What [`prepare`] made, for the pod plans.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prepared {
    pub pull_secret: Option<String>,
    /// The workload secret's name, and the environment variables it holds.
    pub secrets: Option<(String, Vec<String>)>,
    /// Claim names by volume name.
    pub claims: BTreeMap<String, String>,
}

/// Why a workload cannot be prepared.
#[derive(Debug, thiserror::Error)]
pub enum PrepareError {
    /// The cluster refused or did not answer. Unavailable is worth retrying; the others are not.
    #[error(transparent)]
    Cluster(#[from] ClusterError),
    /// Something the workload needs is gone, like a secret deleted since submission. The message
    /// is a sentence for the owner.
    #[error("{0}")]
    Missing(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<quark_store::StoreError> for PrepareError {
    fn from(e: quark_store::StoreError) -> Self {
        PrepareError::Other(e.into())
    }
}

/// Makes what a workload's pods need. `image` contains the written and resolved references, `None` for a native job.
pub async fn prepare(
    state: &AppState,
    owner: &UserRow,
    workload_id: &str,
    image: Option<(&str, &str)>,
    secrets: &[SecretRef],
    mounts: &[VolumeMount],
) -> Result<Prepared, PrepareError> {
    let ns = ids::user_namespace(&owner.username);
    let ns_labels = BTreeMap::from([(labels::OWNER.to_string(), owner.username.clone())]);
    state.cluster.ensure_namespace(&ns, &ns_labels).await?;
    let mut prepared = Prepared::default();

    if let Some((written, pinned)) = image {
        let login = state
            .seams
            .image_resolver()
            .pull(state, owner, written, pinned)
            .await
            .map_err(|e| PrepareError::Missing(e.message))?;
        if let Some(pull) = login {
            state
                .cluster
                .apply_pull_secret(&ns, PULL_SECRET, &pull.host, &pull.user, &pull.password)
                .await?;
            prepared.pull_secret = Some(PULL_SECRET.into());
        }
    }

    if !secrets.is_empty() {
        let mut data = BTreeMap::new();
        for s in secrets {
            let Some(sealed) = state.store.sealed_secret(&owner.id, &s.name).await? else {
                return Err(PrepareError::Missing(format!(
                    "The secret {} no longer exists.",
                    s.name
                )));
            };
            let value = state
                .keys
                .open(crate::work::SECRET_PURPOSE, &sealed)
                .map_err(|_| {
                    PrepareError::Missing(format!(
                        "The secret {} cannot be opened with this server's key.",
                        s.name
                    ))
                })?;
            data.insert(s.env_name(), value);
        }
        let name = secret_name(workload_id);
        state.cluster.apply_secret(&ns, &name, &data).await?;
        prepared.secrets = Some((name, data.into_keys().collect()));
    }

    for m in mounts {
        let Some(volume) = state.store.volume(&owner.id, &m.name).await? else {
            return Err(PrepareError::Missing(format!(
                "The volume {} no longer exists.",
                m.name
            )));
        };
        state
            .cluster
            .ensure_volume(
                &ns,
                &volume.id,
                volume.size,
                state.config.storage_class.as_deref(),
            )
            .await?;
        if volume.node.is_none()
            && let Ok(obs) = state.cluster.volume(&ns, &volume.id).await
            && let Some(node) = obs.node
        {
            state.store.bind_volume(&owner.id, &m.name, &node).await?;
        }
        prepared.claims.insert(m.name.clone(), volume.id);
    }
    Ok(prepared)
}

/// The environment every pod of a workload gets from the platform.
fn platform_env(
    state: &AppState,
    workload_id: &str,
    owner: &str,
    pipeline: Option<&str>,
) -> BTreeMap<String, String> {
    let api = state.config.api_internal_url.as_str().trim_end_matches('/');
    let mut e = BTreeMap::from([
        (env::OWNER.to_string(), owner.to_string()),
        (env::API_URL.to_string(), api.to_string()),
        (
            env::METRICS_URL.to_string(),
            format!("{api}/internal/metrics/push"),
        ),
        (
            env::METRICS_TOKEN.to_string(),
            seams::metrics_token(&state.keys, workload_id),
        ),
    ]);
    if let Some(p) = pipeline {
        e.insert(env::PIPELINE.to_string(), p.to_string());
    }
    e
}

fn mounts(spec_mounts: &[VolumeMount], prepared: &Prepared) -> Vec<VolumeMount> {
    spec_mounts
        .iter()
        .map(|m| VolumeMount {
            name: prepared
                .claims
                .get(&m.name)
                .cloned()
                .unwrap_or_else(|| m.name.clone()),
            ..m.clone()
        })
        .collect()
}

fn secret_env(prepared: &Prepared) -> Vec<SecretEnv> {
    match &prepared.secrets {
        Some((name, keys)) => keys
            .iter()
            .map(|k| SecretEnv {
                env: k.clone(),
                secret: name.clone(),
                key: k.clone(),
            })
            .collect(),
        None => Vec::new(),
    }
}

fn workload_labels(plan: &mut PodPlan, owner: &str, name: &str, pipeline: Option<&str>) {
    plan.labels.insert(labels::OWNER.into(), owner.into());
    plan.labels.insert(labels::NAME.into(), name.into());
    if let Some(p) = pipeline {
        plan.labels.insert(labels::PIPELINE.into(), p.into());
    }
}

/// The plan of one worker of a job. `host` is the node's hostname label.
pub fn job_pod(
    state: &AppState,
    job: &JobRow,
    row: &PodRow,
    host: String,
    prepared: &Prepared,
) -> PodPlan {
    let spec: &JobSpec = &job.spec;
    let mut plan = PodPlan::new(&job.id, row.generation, row.index, RestartPolicy::Never);
    plan.namespace = row.namespace.clone();
    workload_labels(&mut plan, &job.owner, &spec.name, spec.pipeline.as_deref());
    plan.image = job.image.clone();
    plan.command = spec.command.clone();
    plan.args = spec.args.clone();
    plan.working_dir = spec.working_dir.clone();
    let mut e = spec.env.clone();
    e.extend(platform_env(
        state,
        &job.id,
        &job.owner,
        spec.pipeline.as_deref(),
    ));
    e.insert(env::JOB_ID.into(), job.id.clone());
    e.insert(env::JOB_NAME.into(), spec.name.clone());
    e.insert(env::ATTEMPT.into(), row.generation.to_string());
    e.insert(env::WORKER_INDEX.into(), row.index.to_string());
    e.insert(env::WORKERS.into(), spec.workers.to_string());
    plan.env = e;
    plan.secrets = secret_env(prepared);
    plan.resources = row.resources;
    plan.node = Some(host);
    plan.runtime = spec.runtime;
    plan.deadline_seconds = Some(job.max_runtime.secs() + DEADLINE_SLACK_SECONDS);
    if let Some(m) = &spec.metrics {
        plan.ports = vec![m.port];
    }
    if spec.runtime == Runtime::Container {
        plan.volumes = mounts(&spec.volumes, prepared);
    }
    plan.image_pull_secret = prepared.pull_secret.clone();
    if spec.workers > 1 {
        // Workers reach each other as w<index>.<job id> through the job's headless service.
        plan.hostname = Some(format!("w{}", row.index));
        plan.subdomain = Some(job.id.clone());
    }
    plan
}

/// The plan of one replica of a service.
pub fn service_pod(
    state: &AppState,
    service: &ServiceRow,
    row: &PodRow,
    host: String,
    prepared: &Prepared,
) -> PodPlan {
    let spec: &ServiceSpec = &service.spec;
    let mut plan = PodPlan::new(
        &service.id,
        row.generation,
        row.index,
        RestartPolicy::Always,
    );
    plan.namespace = row.namespace.clone();
    workload_labels(
        &mut plan,
        &service.owner,
        &spec.name,
        spec.pipeline.as_deref(),
    );
    plan.image = service.image.clone();
    plan.command = spec.command.clone();
    plan.args = spec.args.clone();
    let mut e = spec.env.clone();
    e.extend(platform_env(
        state,
        &service.id,
        &service.owner,
        spec.pipeline.as_deref(),
    ));
    e.insert(env::SERVICE_ID.into(), service.id.clone());
    e.insert(env::SERVICE_NAME.into(), spec.name.clone());
    plan.env = e;
    plan.secrets = secret_env(prepared);
    plan.resources = row.resources;
    plan.node = Some(host);
    plan.runtime = Runtime::Container;
    let mut ports = vec![spec.port];
    if let Some(m) = &spec.metrics
        && m.port != spec.port
    {
        ports.push(m.port);
    }
    plan.ports = ports;
    plan.readiness = spec.health.as_ref().map(|h| ReadinessProbe {
        path: h.path.clone(),
        port: spec.port,
    });
    plan.volumes = mounts(&spec.volumes, prepared);
    plan.image_pull_secret = prepared.pull_secret.clone();
    plan
}

/// A job's projected deadline when it is admitted: it cannot end later than this.
pub fn projected_deadline(
    now: chrono::DateTime<chrono::Utc>,
    max_runtime: DurationSecs,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let secs = i64::try_from(max_runtime.secs()).ok()?;
    now.checked_add_signed(chrono::TimeDelta::try_seconds(secs)?)
}
