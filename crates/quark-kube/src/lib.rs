//! Kubernetes boundary for the Quark controllers. Only [PodPlan] can create a pod.
//! The caller checks admission and native-runtime permissions before submitting a plan.
//!
//! # ClusterRole for the real adapter
//!
//! | API group | Resources | Verbs |
//! |---|---|---|
//! | core | nodes | list, watch |
//! | core | pods | get, list, watch, create, delete |
//! | core | pods/log | get |
//! | core | namespaces | get, create, patch, delete |
//! | core | services, secrets | create, patch, delete |
//! | core | persistentvolumeclaims | get, create, delete |
//! | core | persistentvolumes | get |
//! | node.k8s.io | runtimeclasses | list |
//! | metrics.k8s.io (optional) | pods, nodes | list |
//!
//! Health also requires GET on the non-resource URL `/version`. Server-side apply
//! uses PATCH and also checks create permission for new objects.
//! Cluster-wide reads include other tenants'
//! resource requests. Only managed pod observations leave the watch.
//! Target writes at dedicated Quark namespaces only. Never forward arbitrary
//! namespace names, labels, secret references or selectors from an API client.

#![deny(missing_docs)]

mod build;
mod fake;
mod observe;
mod real;
mod watch;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures::stream::BoxStream;
use quark_model::{LiveUsage, Memory, NodeInfo, Resources, Runtime, VolumeMount, labels};
use std::collections::BTreeMap;

pub use build::build_pod;
pub use fake::{FakeCluster, Operation};
pub use real::KubeCluster;

/// Failures shared by both adapters.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClusterError {
    /// The requested object is absent.
    #[error("The cluster could not find the object. {0}")]
    NotFound(String),
    /// A different object already occupies the name.
    #[error("The name is already in use. {0}")]
    AlreadyExists(String),
    /// Read the latest object before retrying.
    #[error("The cluster state changed. Refresh and retry. {0}")]
    Conflict(String),
    /// Check the service account and its permissions.
    #[error("Cluster access was denied. Check the service account. {0}")]
    Forbidden(String),
    /// Correct the request before retrying.
    #[error("The cluster request is invalid. {0}")]
    Invalid(String),
    /// A transient error, safe to retry with backoff.
    #[error("The cluster is unavailable. Retry later. {0}")]
    Unavailable(String),
}

/// Result of a cluster operation.
pub type Result<T> = std::result::Result<T, ClusterError>;
/// Kubernetes labels or selector terms.
pub type Labels = BTreeMap<String, String>;
/// A log response, including errors after streaming has begun.
pub type LogStream = BoxStream<'static, Result<Bytes>>;
/// A watch that remains live until the consumer drops it.
pub type EventStream = BoxStream<'static, ClusterEvent>;

/// Trusted settings supplied by the operator.
#[derive(Clone, Debug)]
pub struct ClusterConfig {
    /// Extended resource used for GPU accounting.
    pub gpu_resource: String,
    /// Disabled by default. The controller must also check native permission.
    pub native_runtime_class: Option<String>,
    /// Fixed image field required by Kubernetes even for native execution.
    pub native_image: String,
}
impl Default for ClusterConfig {
    fn default() -> Self {
        Self {
            gpu_resource: "nvidia.com/gpu".into(),
            native_runtime_class: None,
            native_image: "quark-native:1".into(),
        }
    }
}

/// One environment variable from one key in a namespace-local secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretEnv {
    /// Variable to set.
    pub env: String,
    /// Secret name.
    pub secret: String,
    /// Required data key.
    pub key: String,
}

/// HTTP readiness check on the pod itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadinessProbe {
    /// Absolute HTTP request path.
    pub path: String,
    /// Numeric TCP port.
    pub port: u16,
}

/// What a pod is for. Each role has its own naming and labelling rules in the builder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PodRole {
    /// A job's or a service's pod: named `<id>-<attempt or generation>-<index>`, tracked by the
    /// controllers, listed by [`Cluster::list_pods`] and watched.
    #[default]
    Workload,
    /// A tunnel connector Quark runs for an integration (`int-...`): in Quark's namespace for a
    /// platform integration, in the owner's for an account's own. It is named
    /// `<integration id>-<generation>-0`, runs as an unprivileged user with a read-only
    /// root filesystem and no capabilities, and is placed by Kubernetes. Connectors are not
    /// workloads: [`Cluster::list_pods`] and [`Cluster::watch`] leave them out, and their
    /// requests count on their node like another tenant's pod (`NodeObservation::other`), so
    /// the scheduler counts them exactly once. [`Cluster::connectors`] lists them.
    Connector,
}

/// The value of the kind label on connector pods.
pub const CONNECTOR_KIND: &str = "connector";

/// How the node handles container exits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RestartPolicy {
    /// A job attempt ends with the container.
    #[default]
    Never,
    /// A service replica stays up until deleted.
    Always,
}

/// The complete input to the pod builder. Construct after admission and image resolution.
/// Deliberately does not implement Debug because the environment can contain credentials.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PodPlan {
    /// Owner's namespace.
    pub namespace: String,
    /// Workload id, attempt or generation, and replica index joined with hyphens.
    pub name: String,
    /// Controller labels from quark_model::labels. The id is required.
    pub labels: Labels,
    /// Resolved image reference. Ignored for native execution.
    pub image: String,
    /// Entrypoint override.
    pub command: Vec<String>,
    /// Arguments to the entrypoint.
    pub args: Vec<String>,
    /// Absolute working directory.
    pub working_dir: Option<String>,
    /// Literal environment, including controller-injected variables.
    pub env: BTreeMap<String, String>,
    /// Secret references, resolved on the node.
    pub secrets: Vec<SecretEnv>,
    /// Admitted resources for this pod alone.
    pub resources: Resources,
    /// Value of the selected node's kubernetes.io/hostname label.
    /// Leave unset only for platform pods placed by Kubernetes.
    pub node: Option<String>,
    /// Admitted runtime.
    pub runtime: Runtime,
    /// Never for jobs, Always for services.
    pub restart_policy: RestartPolicy,
    /// Active lifetime limit for a job.
    pub deadline_seconds: Option<u64>,
    /// Container TCP ports.
    pub ports: Vec<u16>,
    /// Optional HTTP readiness check.
    pub readiness: Option<ReadinessProbe>,
    /// Named PVCs. Size is used separately by ensure_volume.
    pub volumes: Vec<VolumeMount>,
    /// Namespace-local registry credentials.
    pub image_pull_secret: Option<String>,
    /// DNS label for an individual worker.
    pub hostname: Option<String>,
    /// Name of the workers' headless service.
    pub subdomain: Option<String>,
    /// What the pod is for. Workloads unless set.
    pub role: PodRole,
}
impl PodPlan {
    /// Start a plan with a stable name and workload labels. Fill in namespace,
    /// node, resources, image or native command, and owner before submitting.
    pub fn new(id: &str, generation: u32, index: u32, policy: RestartPolicy) -> Self {
        let mut labels = Labels::from([(labels::ID.into(), id.into())]);
        if policy == RestartPolicy::Never {
            labels.insert(labels::ATTEMPT.into(), generation.to_string());
        }
        Self {
            name: format!("{id}-{generation}-{index}"),
            labels,
            restart_policy: policy,
            ..Self::default()
        }
    }
}

/// Current scheduling information, independent of operator policy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeObservation {
    /// Kubernetes node name.
    pub name: String,
    /// Ready condition is true.
    pub ready: bool,
    /// The node is marked unschedulable.
    pub cordoned: bool,
    /// Physical capacity.
    pub capacity: Resources,
    /// Capacity exposed to pods.
    pub allocatable: Resources,
    /// Requests from running pods outside Quark.
    pub other: Resources,
    /// All labels, including the hostname for placement.
    pub labels: Labels,
    /// Operating system, architecture, kubelet and internal address.
    pub info: NodeInfo,
    /// Container runtime and version reported by the kubelet.
    pub runtime_version: String,
}

/// Main container state. Missing timestamps remain unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContainerState {
    /// No status has arrived yet.
    Unknown,
    /// The node has yet to start the container.
    Waiting {
        /// Kubernetes reason, e.g. ImagePullBackOff.
        reason: String,
        /// Additional diagnostic information.
        message: String,
    },
    /// The entrypoint is executing.
    Running {
        /// Container start time.
        since: Option<DateTime<Utc>>,
    },
    /// The process has stopped.
    Terminated {
        /// Process exit status.
        exit_code: i32,
        /// Includes OOMKilled when confirmed by the node.
        reason: String,
        /// Time the process started, even for short-lived jobs.
        started_at: Option<DateTime<Utc>>,
        /// Time the process stopped.
        finished_at: Option<DateTime<Utc>>,
    },
}

/// A pod without its spec or environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PodObservation {
    /// Distinguishes replacements with the same name.
    pub uid: String,
    /// Namespace containing the pod.
    pub namespace: String,
    /// Pod name.
    pub name: String,
    /// Workload identity and labels.
    pub labels: Labels,
    /// Assigned node, absent before scheduling.
    pub node: Option<String>,
    /// Address assigned to this pod, used for scraping.
    pub pod_ip: Option<String>,
    /// Host address reported by the node.
    pub host_ip: Option<String>,
    /// Kubernetes phase.
    pub phase: String,
    /// Pod-level reason, including DeadlineExceeded.
    pub reason: Option<String>,
    /// Current main container state.
    pub state: ContainerState,
    /// Previous instance, when available.
    pub last_state: Option<ContainerState>,
    /// Restarts reported by the node.
    pub restart_count: u32,
    /// Ready for service traffic.
    pub ready: bool,
    /// Scheduler explanation when placement failed.
    pub unschedulable: Option<String>,
    /// Pod start time, which can precede container start.
    pub started_at: Option<DateTime<Utc>>,
    /// Set once deletion begins.
    pub deletion_timestamp: Option<DateTime<Utc>>,
}

/// An initial snapshot or incremental change. Reconcile by UID across relists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClusterEvent {
    /// A managed pod appeared or changed.
    PodObserved(PodObservation),
    /// Last known identity and status of a removed pod.
    PodGone(PodObservation),
    /// A node appeared or changed.
    NodeObserved(NodeObservation),
    /// The named node vanished.
    NodeGone(String),
    /// All nodes and managed pods have been replayed.
    Resynced,
}

/// Parameters for a single pod's log.
#[derive(Clone, Copy, Debug, Default)]
pub struct LogOptions {
    /// Stream new output after the initial history.
    pub follow: bool,
    /// Limit initial history to the last N lines.
    pub tail_lines: Option<u32>,
    /// Limit history by age.
    pub since_seconds: Option<u32>,
    /// Prefix each line with its UTC time.
    pub timestamps: bool,
    /// Read the previous container instance.
    pub previous: bool,
}

/// State of a persistent claim.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VolumeObservation {
    /// The claim has bound to a volume.
    pub bound: bool,
    /// Unique node required by the volume, if any.
    pub node: Option<String>,
}

/// Optional live measurements for display only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    /// Usage by node name.
    pub nodes: BTreeMap<String, LiveUsage>,
    /// Usage by (namespace, pod name), summed over containers.
    pub pods: BTreeMap<(String, String), LiveUsage>,
}

/// All cluster access used by Quark. Writes tolerate replay after a controller restart.
#[async_trait]
pub trait Cluster: Send + Sync {
    /// Reach the API and return its version.
    async fn health(&self) -> Result<String>;
    /// Observe placement capacity and other tenants' requests.
    async fn nodes(&self) -> Result<Vec<NodeObservation>>;
    /// RuntimeClass names registered in this cluster.
    async fn runtime_classes(&self) -> Result<Vec<String>>;
    /// Create a namespace or reconcile its labels.
    async fn ensure_namespace(&self, namespace: &str, labels: &Labels) -> Result<()>;
    /// Remove a managed namespace and its contents.
    async fn delete_namespace(&self, namespace: &str) -> Result<()>;
    /// Create one pod or return an existing matching instance.
    async fn create_pod(&self, plan: &PodPlan) -> Result<PodObservation>;
    /// Delete a pod. Force requests zero grace.
    async fn delete_pod(
        &self,
        namespace: &str,
        name: &str,
        grace_seconds: u32,
        force: bool,
    ) -> Result<()>;
    /// Read one pod or return NotFound.
    async fn get_pod(&self, namespace: &str, name: &str) -> Result<PodObservation>;
    /// Managed workload pods across namespaces, optionally filtered by workload id. Connector
    /// pods are not included.
    async fn list_pods(&self, workload: Option<&str>) -> Result<Vec<PodObservation>>;
    /// Connector pods ([`PodRole::Connector`]) across namespaces.
    async fn connectors(&self) -> Result<Vec<PodObservation>>;
    /// Snapshot and follow cluster changes until dropped.
    fn watch(&self) -> EventStream;
    /// Read a log without requiring UTF-8 or complete lines.
    async fn logs(&self, namespace: &str, name: &str, options: LogOptions) -> Result<LogStream>;
    /// Reconcile one TCP service. Headless services publish unready workers for discovery.
    async fn apply_service(
        &self,
        namespace: &str,
        name: &str,
        selector: &Labels,
        port: u16,
        headless: bool,
    ) -> Result<()>;
    /// Delete either service type.
    async fn delete_service(&self, namespace: &str, name: &str) -> Result<()>;
    /// Replace an opaque secret's data.
    async fn apply_secret(
        &self,
        namespace: &str,
        name: &str,
        data: &BTreeMap<String, Vec<u8>>,
    ) -> Result<()>;
    /// Install credentials for one registry.
    async fn apply_pull_secret(
        &self,
        namespace: &str,
        name: &str,
        host: &str,
        user: &str,
        password: &str,
    ) -> Result<()>;
    /// Delete either secret type.
    async fn delete_secret(&self, namespace: &str, name: &str) -> Result<()>;
    /// Ensure a ReadWriteOnce claim. Omit class to use the cluster default.
    async fn ensure_volume(
        &self,
        namespace: &str,
        name: &str,
        size: Memory,
        class: Option<&str>,
    ) -> Result<()>;
    /// Inspect claim binding and required node affinity.
    async fn volume(&self, namespace: &str, name: &str) -> Result<VolumeObservation>;
    /// Delete the claim. The storage class controls data retention.
    async fn delete_volume(&self, namespace: &str, name: &str) -> Result<()>;
    /// None when the metrics API is not installed.
    async fn metrics(&self) -> Result<Option<Metrics>>;
}
