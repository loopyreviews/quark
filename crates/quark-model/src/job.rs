//! Jobs: work that runs to completion, waits its turn in the queue and is charged in compute units.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Violation;
use crate::cu::Cu;
use crate::ids::{validate_env_name, validate_name};
use crate::resources::{DurationSecs, Memory, Resources};
use crate::usage::WindowUsage;

/// Where a job sits in the queue's order. Higher runs first; within one priority, first come
/// first served.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

impl Priority {
    pub const ALL: [Priority; 4] = [
        Priority::Low,
        Priority::Normal,
        Priority::High,
        Priority::Urgent,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }

    /// A number for ordering and for storage. Gaps leave room for new levels.
    pub const fn rank(self) -> i32 {
        match self {
            Priority::Low => 10,
            Priority::Normal => 20,
            Priority::High => 30,
            Priority::Urgent => 40,
        }
    }

    pub const fn from_rank(rank: i32) -> Priority {
        match rank {
            r if r >= 40 => Priority::Urgent,
            r if r >= 30 => Priority::High,
            r if r >= 20 => Priority::Normal,
            _ => Priority::Low,
        }
    }
}

impl std::str::FromStr for Priority {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "low" => Ok(Priority::Low),
            "normal" => Ok(Priority::Normal),
            "high" => Ok(Priority::High),
            "urgent" => Ok(Priority::Urgent),
            other => Err(format!(
                "unknown priority \"{other}\"; use low, normal, high or urgent"
            )),
        }
    }
}

/// How a workload executes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    /// A container from an image. The default, and isolated from the node.
    #[default]
    Container,
    /// A process started directly on the node, as the node's user, with the node's GPU and files.
    /// No image and no isolation: only for users the policy trusts with it.
    Native,
}

/// When a job that waits on others may start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterPolicy {
    /// Start once every job it waits on succeeded. If one fails or is cancelled, so is this job.
    #[default]
    Succeeded,
    /// Start once every job it waits on finished, however it ended.
    Finished,
}

/// A secret of the owner's, handed to the workload as an environment variable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretRef {
    /// The secret's name.
    pub name: String,
    /// The environment variable to set. Defaults to the secret's name in upper snake case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

impl SecretRef {
    /// The environment variable this reference sets.
    pub fn env_name(&self) -> String {
        self.env
            .clone()
            .unwrap_or_else(|| self.name.to_ascii_uppercase().replace('-', "_"))
    }
}

/// A Prometheus endpoint the workload serves. Quark scrapes it for as long as the workload runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsSpec {
    pub port: u16,
    #[serde(default = "default_metrics_path")]
    pub path: String,
    /// Seconds between scrapes.
    #[serde(default = "default_metrics_interval")]
    pub interval: DurationSecs,
}

fn default_metrics_path() -> String {
    "/metrics".into()
}

fn default_metrics_interval() -> DurationSecs {
    DurationSecs(15)
}

/// A named volume of the owner's, mounted into the workload. It is created on first use and
/// outlives the job, so later stages of a pipeline can read what earlier ones wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeMount {
    /// The volume's name, unique per owner.
    pub name: String,
    /// Where it appears in the container. An absolute path.
    pub path: String,
    /// The size to create it with if it does not exist yet. Ignored afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Memory>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

/// What to run. This is everything a user says about a job; Quark builds the pod from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    /// A name for people. Many jobs may share one.
    pub name: String,
    /// The image to run. `<user>/<repo>:<tag>` names an image in Quark's registry; anything with a
    /// registry host is pulled from there. Required for container jobs, ignored for native ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Replaces the image's entrypoint. Required for native jobs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Replaces the image's default arguments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<SecretRef>,
    /// What each worker gets. Requests and limits are the same: the job is charged for exactly this.
    pub resources: Resources,
    /// How many identical workers run in parallel. Each gets `QUARK_WORKER_INDEX`.
    #[serde(default = "one")]
    pub workers: u32,
    /// The longest the job may run before it is stopped. It also sizes the compute units reserved
    /// when the job is admitted. Defaults to the platform's setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runtime: Option<DurationSecs>,
    /// How many times a failed attempt is retried. Defaults to the platform's setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retries: Option<u32>,
    #[serde(default)]
    pub priority: Priority,
    /// Jobs that must finish first: ids, or in a manifest the names of other jobs in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(default)]
    pub after_policy: AfterPolicy,
    #[serde(default)]
    pub runtime: Runtime,
    /// Run only on this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Run only on nodes of this pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<MetricsSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<VolumeMount>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// An urgent job of a user who may preempt can stop this one; it then goes back in the queue.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preemptible: bool,
    /// The pipeline this job belongs to. Set by `apply`; groups jobs for listing and dashboards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
}

fn one() -> u32 {
    1
}

impl JobSpec {
    /// A minimal container job. Everything else takes its default.
    pub fn new(name: impl Into<String>, image: impl Into<String>, resources: Resources) -> JobSpec {
        JobSpec {
            name: name.into(),
            image: Some(image.into()),
            command: Vec::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            secrets: Vec::new(),
            resources,
            workers: 1,
            max_runtime: None,
            retries: None,
            priority: Priority::Normal,
            after: Vec::new(),
            after_policy: AfterPolicy::Succeeded,
            runtime: Runtime::Container,
            node: None,
            pool: None,
            working_dir: None,
            metrics: None,
            volumes: Vec::new(),
            labels: BTreeMap::new(),
            preemptible: false,
            pipeline: None,
        }
    }

    /// Resources of all workers together.
    pub fn total_resources(&self) -> Resources {
        self.resources.times(self.workers.max(1))
    }

    /// Everything wrong with the spec on its own, before policy or capacity. Empty means well formed.
    pub fn validate(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        if let Err(e) = validate_name("job name", &self.name) {
            out.push(Violation::new("name", "invalid_name", e.to_string()));
        }
        match self.runtime {
            Runtime::Container => match self.image.as_deref().map(str::trim) {
                None | Some("") => out.push(Violation::new(
                    "image",
                    "image_required",
                    "A container job needs an image.",
                )),
                Some(image) => out.extend(validate_image("image", image)),
            },
            Runtime::Native => {
                if self.command.is_empty() {
                    out.push(Violation::new(
                        "command",
                        "command_required",
                        "A native job needs a command: there is no image to supply one.",
                    ));
                }
                if !self.volumes.is_empty() {
                    out.push(Violation::new(
                        "volumes",
                        "volumes_not_supported",
                        "Native jobs run on the node's own filesystem and cannot mount volumes.",
                    ));
                }
            }
        }
        out.extend(validate_workload_basics(
            &self.resources,
            &self.env,
            &self.secrets,
            self.metrics.as_ref(),
            &self.volumes,
            &self.labels,
        ));
        if self.workers == 0 {
            out.push(Violation::new(
                "workers",
                "invalid_workers",
                "A job needs at least one worker.",
            ));
        }
        if let Some(rt) = self.max_runtime
            && rt.secs() == 0
        {
            out.push(Violation::new(
                "max_runtime",
                "invalid_runtime",
                "max_runtime must be above zero, like 30m or 2h.",
            ));
        }
        if let Some(dir) = &self.working_dir
            && !dir.starts_with('/')
        {
            out.push(Violation::new(
                "working_dir",
                "invalid_path",
                "working_dir must be an absolute path.",
            ));
        }
        for (i, dep) in self.after.iter().enumerate() {
            if dep.trim().is_empty() {
                out.push(Violation::new(
                    format!("after[{i}]"),
                    "invalid_reference",
                    "An entry in after is empty.",
                ));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for dep in &self.after {
            if !seen.insert(dep) {
                out.push(Violation::new(
                    "after",
                    "duplicate_reference",
                    format!("\"{dep}\" is listed twice in after."),
                ));
            }
        }
        if let Some(p) = &self.pipeline
            && let Err(e) = validate_name("pipeline name", p)
        {
            out.push(Violation::new("pipeline", "invalid_name", e.to_string()));
        }
        out
    }
}

/// Checks shared by jobs and services.
pub(crate) fn validate_workload_basics(
    resources: &Resources,
    env: &BTreeMap<String, String>,
    secrets: &[SecretRef],
    metrics: Option<&MetricsSpec>,
    volumes: &[VolumeMount],
    labels: &BTreeMap<String, String>,
) -> Vec<Violation> {
    let mut out = Vec::new();
    if resources.cpu.is_zero() {
        out.push(Violation::new(
            "resources.cpu",
            "cpu_required",
            "Say how much CPU each worker needs, like 2 or 500m.",
        ));
    }
    if resources.memory.is_zero() {
        out.push(Violation::new(
            "resources.memory",
            "memory_required",
            "Say how much memory each worker needs, like 4Gi.",
        ));
    } else if resources.memory.mib() < 16 {
        out.push(Violation::new(
            "resources.memory",
            "memory_too_small",
            "Memory must be at least 16Mi.",
        ));
    }
    for name in env.keys() {
        if let Err(e) = validate_env_name(name) {
            out.push(Violation::new(
                format!("env.{name}"),
                "invalid_env",
                e.to_string(),
            ));
        }
    }
    let mut env_names: std::collections::BTreeSet<String> = env.keys().cloned().collect();
    for (i, s) in secrets.iter().enumerate() {
        if let Err(e) = validate_name("secret name", &s.name) {
            out.push(Violation::new(
                format!("secrets[{i}].name"),
                "invalid_name",
                e.to_string(),
            ));
        }
        let var = s.env_name();
        if let Err(e) = validate_env_name(&var) {
            out.push(Violation::new(
                format!("secrets[{i}].env"),
                "invalid_env",
                e.to_string(),
            ));
        }
        if !env_names.insert(var.clone()) {
            out.push(Violation::new(
                format!("secrets[{i}].env"),
                "duplicate_env",
                format!("{var} is set more than once."),
            ));
        }
    }
    if let Some(m) = metrics {
        if m.port == 0 {
            out.push(Violation::new(
                "metrics.port",
                "invalid_port",
                "metrics.port must be between 1 and 65535.",
            ));
        }
        if !m.path.starts_with('/') {
            out.push(Violation::new(
                "metrics.path",
                "invalid_path",
                "metrics.path must start with a slash.",
            ));
        }
        if !(5..=3600).contains(&m.interval.secs()) {
            out.push(Violation::new(
                "metrics.interval",
                "invalid_interval",
                "metrics.interval must be between 5s and 1h.",
            ));
        }
    }
    let mut paths = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for (i, v) in volumes.iter().enumerate() {
        if let Err(e) = validate_name("volume name", &v.name) {
            out.push(Violation::new(
                format!("volumes[{i}].name"),
                "invalid_name",
                e.to_string(),
            ));
        }
        // Nothing but slashes is the root however many there are.
        let root = v.path.trim_matches('/').is_empty();
        if !v.path.starts_with('/') || root || v.path.split('/').any(|part| part == "..") {
            out.push(Violation::new(
                format!("volumes[{i}].path"),
                "invalid_path",
                "A volume path must be absolute, not the root, and without \"..\".",
            ));
        }
        if !paths.insert(v.path.trim_end_matches('/')) {
            out.push(Violation::new(
                format!("volumes[{i}].path"),
                "duplicate_path",
                format!("{} is mounted more than once.", v.path),
            ));
        }
        if !names.insert(&v.name) {
            out.push(Violation::new(
                format!("volumes[{i}].name"),
                "duplicate_volume",
                format!("The volume \"{}\" is mounted more than once.", v.name),
            ));
        }
    }
    for (k, v) in labels {
        let key_ok = !k.is_empty()
            && k.len() <= 63
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        let value_ok = v.len() <= 63
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !key_ok || !value_ok {
            out.push(Violation::new(
                format!("labels.{k}"),
                "invalid_label",
                "Label keys and values are at most 63 letters, digits, hyphens, underscores or dots.",
            ));
        }
    }
    out
}

/// A light check of an image reference: enough to catch typos before the cluster does.
pub(crate) fn validate_image(field: &str, image: &str) -> Vec<Violation> {
    let mut out = Vec::new();
    let bad = image.len() > 512
        || image.chars().any(|c| c.is_whitespace() || c.is_control())
        || image.starts_with(['/', ':', '@', '-'])
        || image.ends_with(['/', ':', '@'])
        || image.contains("//")
        || image.contains("..");
    if bad {
        out.push(Violation::new(
            field,
            "invalid_image",
            format!(
                "\"{image}\" is not an image reference like ada/train:1 or ghcr.io/org/app:1.2."
            ),
        ));
    }
    out
}

/// Where a job is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Waiting its turn. `reason` says for what.
    Queued,
    /// Admitted: compute units reserved, pods created, images pulling.
    Starting,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    /// Stopped for running longer than its `max_runtime`.
    TimedOut,
}

impl JobState {
    pub const ALL: [JobState; 7] = [
        JobState::Queued,
        JobState::Starting,
        JobState::Running,
        JobState::Succeeded,
        JobState::Failed,
        JobState::Cancelled,
        JobState::TimedOut,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Starting => "starting",
            JobState::Running => "running",
            JobState::Succeeded => "succeeded",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
            JobState::TimedOut => "timed_out",
        }
    }

    /// The job will not change state again.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            JobState::Succeeded | JobState::Failed | JobState::Cancelled | JobState::TimedOut
        )
    }

    /// The job holds resources and a compute-unit reservation.
    pub const fn is_active(self) -> bool {
        matches!(self, JobState::Starting | JobState::Running)
    }
}

impl std::str::FromStr for JobState {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        JobState::ALL.into_iter().find(|st| st.as_str() == s).ok_or_else(|| {
            format!("unknown job state \"{s}\"; use queued, starting, running, succeeded, failed, cancelled or timed_out")
        })
    }
}

/// Stable codes for `Job.reason`. Free-form text for people goes in `Job.message`.
pub mod reason {
    /// Queued: nothing has looked at the job yet.
    pub const PENDING: &str = "pending";
    /// Queued: no node has room for it right now.
    pub const CAPACITY: &str = "capacity";
    /// Queued: it would take the owner past a compute-unit limit; it waits for the window to roll over.
    pub const QUOTA: &str = "quota";
    /// Queued: jobs it comes after have not finished.
    pub const DEPENDENCY: &str = "dependency";
    /// Queued: the owner already runs as many jobs as their policy allows.
    pub const CONCURRENCY: &str = "concurrency";
    /// Queued: held by its owner or an admin.
    pub const HELD: &str = "held";
    /// Queued: jobs ahead of it are waiting for the same room, and it may not jump them.
    pub const BEHIND: &str = "behind";
    /// Queued again after an urgent job displaced it.
    pub const PREEMPTED: &str = "preempted";
    /// Queued again after its node restarted or was lost.
    pub const NODE_LOST: &str = "node_lost";
    /// Never able to run: it asks for more than any node has.
    pub const UNSCHEDULABLE: &str = "unschedulable";
    /// Failed: a worker exited with a non-zero status.
    pub const EXIT_CODE: &str = "exit_code";
    /// Failed: a worker used more memory than it asked for.
    pub const OUT_OF_MEMORY: &str = "out_of_memory";
    /// Failed: the image could not be pulled.
    pub const IMAGE_PULL: &str = "image_pull";
    /// Failed or cancelled: a job it came after did not succeed.
    pub const DEPENDENCY_FAILED: &str = "dependency_failed";
    /// Cancelled by a person or a token.
    pub const CANCELLED: &str = "cancelled";
    /// Timed out: it ran past `max_runtime`.
    pub const DEADLINE: &str = "deadline";
    /// Failed: the cluster refused or lost the workload.
    pub const CLUSTER_ERROR: &str = "cluster_error";
}

/// Compute units of one workload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CuInfo {
    /// Units per hour while it holds its resources (all workers or replicas together).
    pub rate: Cu,
    /// Units still set aside for the rest of its allowed runtime. Zero once it is finished.
    pub reserved: Cu,
    /// Units consumed so far.
    pub used: Cu,
}

/// Where a queued job stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueInfo {
    /// 1 is next. Counted among jobs that are waiting for room, in queue order.
    pub position: u32,
    /// Ids of unfinished jobs this one comes after.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting_on: Vec<String>,
    /// When it is expected to start, if that can be worked out from the runtimes of what is ahead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_start: Option<DateTime<Utc>>,
}

/// A job as the API returns it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    /// The owner's username.
    pub owner: String,
    /// The owner's profile picture, when they have one. See `User::avatar_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_avatar_url: Option<String>,
    pub spec: JobSpec,
    pub state: JobState,
    /// A stable code for why it is in this state. See [`reason`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The same, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Held jobs stay queued until released.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueInfo>,
    pub cu: CuInfo,
    /// The runtime it is held to: its own `max_runtime` or the platform default at submission.
    pub max_runtime: DurationSecs,
    /// The image after resolving registry shorthand, as the cluster pulls it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// How many times it has been started. Above 1 after a retry, a preemption or a lost node.
    pub attempt: u32,
    /// The exit status of the worker that decided the outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Nodes its workers run or ran on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<String>,
    pub submitted_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    /// The dashboard page for this job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Changes to a job that has not finished.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobPatch {
    /// Queued jobs only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// Queued jobs only. Replaces the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Vec<String>>,
    /// Queued jobs only. Hold or release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<bool>,
}

/// One timeline entry of a job or service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkloadEvent {
    pub at: DateTime<Utc>,
    /// A stable code: `submitted`, `admitted`, `started`, `retrying`, `succeeded`, `failed`, ...
    pub kind: String,
    pub message: String,
}

/// What a spec would cost and when it could run. Returned by `estimate` and by every dry run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    /// Units per hour while running, all workers together.
    pub rate: Cu,
    /// The most it can cost: the rate times the runtime it is held to. Reserved on admission.
    pub max_cost: Cu,
    pub max_runtime: DurationSecs,
    /// Some node could run it, ignoring what is busy now.
    pub schedulable: bool,
    /// It could start right now.
    pub fits_now: bool,
    /// When it is expected to start if submitted now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_start: Option<DateTime<Utc>>,
    /// Jobs that would be ahead of it in the queue.
    pub queue_ahead: u32,
    /// The owner's weekly window after reserving this.
    pub week: WindowUsage,
    /// The owner's monthly window after reserving this.
    pub month: WindowUsage,
    /// It stays within both limits.
    pub within_limits: bool,
    /// Things the policy or the cluster refuses. Not empty means the spec would be rejected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<Violation>,
    /// Things worth knowing that do not stop it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Ways to make it start sooner or cost less.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
}

/// One row of the queue view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub position: u32,
    pub job: Job,
}

/// The queue as a whole: what runs, and what waits in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Queue {
    pub running: Vec<Job>,
    pub waiting: Vec<QueueEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> JobSpec {
        JobSpec::new("train", "ada/train:1", Resources::new(2000, 4096, 0))
    }

    #[test]
    fn minimal_spec_is_valid_and_reads_from_yaml() {
        assert!(spec().validate().is_empty());
        let yaml = "name: train\nimage: ada/train:1\nresources: {cpu: 2, memory: 4Gi}\nmax_runtime: 2h\npriority: high\nafter: [prep]\n";
        let s: JobSpec = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(s.resources, Resources::new(2000, 4096, 0));
        assert_eq!(s.max_runtime, Some(DurationSecs(7200)));
        assert_eq!(s.priority, Priority::High);
        assert_eq!(s.workers, 1);
        assert!(s.validate().is_empty());
    }

    #[test]
    fn spec_round_trips_through_json() {
        let mut s = spec();
        s.env.insert("EPOCHS".into(), "10".into());
        s.secrets.push(SecretRef {
            name: "hf-token".into(),
            env: None,
        });
        s.metrics = Some(MetricsSpec {
            port: 9090,
            path: "/metrics".into(),
            interval: DurationSecs(15),
        });
        s.volumes.push(VolumeMount {
            name: "data".into(),
            path: "/data".into(),
            size: Some(Memory::from_gib(10)),
            read_only: false,
        });
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<JobSpec>(&json).unwrap(), s);
        assert!(s.validate().is_empty(), "{:?}", s.validate());
    }

    #[test]
    fn unknown_fields_are_refused() {
        let err = serde_json::from_str::<JobSpec>(r#"{"name":"a","image":"b","resources":{"cpu":1,"memory":"1Gi"},"runtimeClassName":"darwin"}"#)
            .unwrap_err();
        assert!(err.to_string().contains("runtimeClassName"));
    }

    #[test]
    fn validation_names_each_problem() {
        let mut s = spec();
        s.name = "Bad Name".into();
        s.image = Some("has space".into());
        s.resources = Resources::ZERO;
        s.workers = 0;
        s.env.insert("QUARK_JOB_ID".into(), "x".into());
        s.after = vec!["j-1".into(), "j-1".into()];
        s.working_dir = Some("relative".into());
        let codes: Vec<String> = s.validate().into_iter().map(|v| v.code).collect();
        for code in [
            "invalid_name",
            "invalid_image",
            "cpu_required",
            "memory_required",
            "invalid_env",
            "invalid_workers",
            "invalid_path",
            "duplicate_reference",
        ] {
            assert!(
                codes.iter().any(|c| c == code),
                "missing {code} in {codes:?}"
            );
        }
    }

    #[test]
    fn a_volume_mounts_at_an_absolute_path_below_the_root() {
        let mount = |path: &str| VolumeMount {
            name: "data".into(),
            path: path.into(),
            size: None,
            read_only: false,
        };
        let problems = |path: &str| -> Vec<(String, String)> {
            let mut s = spec();
            s.volumes = vec![mount(path)];
            s.validate()
                .into_iter()
                .map(|v| (v.field, v.code))
                .collect()
        };
        for good in ["/data", "/data/", "/mnt/data-2", "/a/b/c"] {
            assert!(problems(good).is_empty(), "{good}: {:?}", problems(good));
        }
        for bad in [
            "",
            "data",
            "./data",
            "/",
            "//",
            "///",
            "/data/../etc",
            "/..",
        ] {
            assert_eq!(
                problems(bad),
                [("volumes[0].path".to_string(), "invalid_path".to_string())],
                "{bad:?}"
            );
        }

        // One path is one mount, with or without a slash at its end, and so is one volume.
        let mut s = spec();
        s.volumes = vec![mount("/data"), mount("/data/")];
        s.volumes[1].name = "other".into();
        let codes: Vec<String> = s.validate().into_iter().map(|v| v.code).collect();
        assert_eq!(codes, ["duplicate_path"]);
        s.volumes[1] = mount("/elsewhere");
        let codes: Vec<String> = s.validate().into_iter().map(|v| v.code).collect();
        assert_eq!(codes, ["duplicate_volume"]);
    }

    #[test]
    fn native_jobs_need_a_command_and_no_image() {
        let mut s = spec();
        s.runtime = Runtime::Native;
        s.image = None;
        assert_eq!(s.validate()[0].code, "command_required");
        s.command = vec!["python".into(), "train.py".into()];
        assert!(s.validate().is_empty());
    }

    #[test]
    fn secret_env_names_default_and_collide() {
        let r = SecretRef {
            name: "hf-token".into(),
            env: None,
        };
        assert_eq!(r.env_name(), "HF_TOKEN");
        let mut s = spec();
        s.env.insert("HF_TOKEN".into(), "x".into());
        s.secrets.push(r);
        assert!(s.validate().iter().any(|v| v.code == "duplicate_env"));
    }

    #[test]
    fn priority_orders_and_ranks() {
        assert!(
            Priority::Urgent > Priority::High
                && Priority::High > Priority::Normal
                && Priority::Normal > Priority::Low
        );
        for p in Priority::ALL {
            assert_eq!(Priority::from_rank(p.rank()), p);
            assert_eq!(p.as_str().parse::<Priority>().unwrap(), p);
        }
        assert!("asap".parse::<Priority>().is_err());
    }

    #[test]
    fn states() {
        for st in JobState::ALL {
            assert_eq!(st.as_str().parse::<JobState>().unwrap(), st);
            assert_eq!(
                serde_json::to_string(&st).unwrap(),
                format!("\"{}\"", st.as_str())
            );
        }
        assert!(JobState::TimedOut.is_terminal());
        assert!(!JobState::Queued.is_terminal());
        assert!(JobState::Starting.is_active());
        assert!(!JobState::Queued.is_active());
    }

    #[test]
    fn total_resources_multiply_by_workers() {
        let mut s = spec();
        s.workers = 3;
        assert_eq!(s.total_resources(), Resources::new(6000, 12_288, 0));
    }
}
