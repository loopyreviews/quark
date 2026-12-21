//! Wire types of the Quark API.
//!
//! This crate is the contract between the server, the `quark` command and the dashboard. It holds
//! data and the rules that belong to the data: parsing, validation, compute-unit arithmetic. It
//! does no I/O. A change here is a change to the API: update `docs/api.md` and both clients with it.
//!
//! Conventions of the wire format:
//!
//! - Keys and enum values are `lower_snake_case`.
//! - Times are RFC 3339 in UTC. Durations are whole seconds on output; on input they may also be
//!   strings like `"30m"` or `"2h"`.
//! - CPU and memory are Kubernetes-style quantity strings (`"500m"`, `"8Gi"`); CPU may also be a
//!   bare number of cores on input.
//! - Compute units are numbers rounded to four places.
//! - Specs refuse unknown fields, so a typo is an error rather than a silently ignored setting.

pub mod cu;
pub mod error;
pub mod ids;
pub mod job;
pub mod mail;
pub mod node;
pub mod platform;
pub mod policy;
pub mod resources;
pub mod service;
pub mod settings;
pub mod usage;
pub mod user;

pub use cu::{Cu, CuMode, CuWeights, Window, WindowKind};
pub use error::{ApiError, ErrorBody, ErrorCode, PAGE_DEFAULT, PAGE_MAX, Page, Violation, exit};
pub use ids::{IdKind, new_id};
pub use job::{
    AfterPolicy, CuInfo, Estimate, Job, JobPatch, JobSpec, JobState, MetricsSpec, Priority, Queue,
    QueueEntry, QueueInfo, Runtime, SecretRef, VolumeMount, WorkloadEvent,
};
pub use mail::{
    Delivery, MailProvider, MailSettings, MailSource, MailTest, SesSettings, SetMailSettings,
    SmtpSecurity, SmtpSettings,
};
pub use node::{DEFAULT_POOL, LiveUsage, Node, NodeInfo, NodePatch};
pub use platform::{
    Applied, AuditEvent, AuditOutcome, Change, Chart, ChartKind, CloudflareSetup, Dashboard,
    DashboardSpec, DashboardTarget, DomainSetup, GcReport, ImageTag, Integration, IntegrationScope,
    IntegrationStatus, Manifest, MetricQuery, MetricResult, MetricSeries, Pipeline, Plan,
    PlanAction, PlannedItem, PlannedPage, RegistryUsage, Repository, Retention, Secret, SetSecret,
    Volume,
};
pub use policy::{Policy, PolicyPatch, Role};
pub use resources::{Cpu, DurationSecs, Memory, QuantityError, Resources};
pub use service::{
    Access, Control, ControlAction, ControlSpec, Expose, HealthCheck, Service, ServicePatch,
    ServiceSpec, ServiceState, ServiceUrl,
};
pub use settings::{
    Defaults, Features, GatewayInfo, QueueSettings, RegistryInfo, RolePolicies, ServerInfo,
    Settings,
};
pub use usage::{
    Capacity, NodeUsage, UsageGroup, UsageLine, UsageSeries, UsageSummary, UserUsage, WindowUsage,
};
pub use user::{AVATAR_MAX_BYTES, AvatarKind, avatar_url};
pub use user::{
    AcceptInvite, ChangeEmail, ChangePassword, ConfirmEmail, ConfirmedEmail, CreateToken,
    CreateUser, CreatedToken, CreatedUser, DeviceCode, DeviceDecision, DeviceGrant, DevicePoll,
    DeviceRequest, DeviceStart, EmailChange, ForgotPassword, Invite, InviteKind, Login, Me,
    PendingEmail, Scope, Setup, Token, UpdateUser, User, UserRef, UserStatus,
};

/// The API version segment of every route: `/api/v1/...`.
pub const API_PREFIX: &str = "/api/v1";

/// Labels and annotations Quark puts on what it creates in the cluster. Controllers find their
/// objects by these, and the metrics pipeline turns them into series labels.
pub mod labels {
    /// `quark` on everything Quark manages.
    pub const MANAGED_BY: &str = "app.kubernetes.io/managed-by";
    pub const MANAGED_BY_VALUE: &str = "quark";
    /// `job` or `service`.
    pub const KIND: &str = "quark.dev/kind";
    /// The job or service id.
    pub const ID: &str = "quark.dev/id";
    /// The workload's name, as its owner wrote it.
    pub const NAME: &str = "quark.dev/name";
    /// The owner's username.
    pub const OWNER: &str = "quark.dev/owner";
    /// The pipeline, when it belongs to one.
    pub const PIPELINE: &str = "quark.dev/pipeline";
    /// The attempt number of a job's pods.
    pub const ATTEMPT: &str = "quark.dev/attempt";
    /// On nodes: the pool the node belongs to.
    pub const POOL: &str = "quark.dev/pool";
}

/// Environment variables Quark sets in every workload. Specs may not set names starting with `QUARK_`.
pub mod env {
    pub const JOB_ID: &str = "QUARK_JOB_ID";
    pub const JOB_NAME: &str = "QUARK_JOB_NAME";
    pub const SERVICE_ID: &str = "QUARK_SERVICE_ID";
    pub const SERVICE_NAME: &str = "QUARK_SERVICE_NAME";
    pub const OWNER: &str = "QUARK_OWNER";
    pub const PIPELINE: &str = "QUARK_PIPELINE";
    /// Starts at 1 and goes up each time the job is started again: a retry, a preemption, a lost node.
    pub const ATTEMPT: &str = "QUARK_ATTEMPT";
    /// The index of this worker, from 0.
    pub const WORKER_INDEX: &str = "QUARK_WORKER_INDEX";
    /// How many workers the job has.
    pub const WORKERS: &str = "QUARK_WORKERS";
    /// Where a workload pushes metrics in the Prometheus text format: an HTTP POST to this URL.
    pub const METRICS_URL: &str = "QUARK_METRICS_URL";
    /// A token for the push URL and nothing else.
    pub const METRICS_TOKEN: &str = "QUARK_METRICS_TOKEN";
    /// The API's address inside the cluster.
    pub const API_URL: &str = "QUARK_API_URL";
}
