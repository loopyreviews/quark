//! Roles and policies: what each user may do and how much they may use.
//!
//! Every user has a role. A role has a default [`Policy`], kept in the platform settings so an
//! admin can change it. A user may also carry a [`PolicyPatch`] that overrides single fields:
//! "Grace may use urgent priority", "Linus gets 2,000 units a month". The effective policy is the
//! role default with the user's patch applied.

use serde::{Deserialize, Serialize};

use crate::Violation;
use crate::cu::Cu;
use crate::job::{JobSpec, Priority, Runtime};
use crate::resources::{Cpu, DurationSecs, Memory};
use crate::service::ServiceSpec;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Manages users, nodes, settings and integrations, and sees everyone's work.
    Admin,
    /// Runs jobs and services within their policy.
    #[default]
    Member,
    /// Reads everything they are allowed to see and changes nothing.
    Viewer,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Admin, Role::Member, Role::Viewer];

    pub const fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Member => "member",
            Role::Viewer => "viewer",
        }
    }
}

impl std::str::FromStr for Role {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "admin" => Ok(Role::Admin),
            "member" => Ok(Role::Member),
            "viewer" => Ok(Role::Viewer),
            other => Err(format!(
                "unknown role \"{other}\"; use admin, member or viewer"
            )),
        }
    }
}

/// The effective policy of one user: every field decided.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// May submit jobs.
    pub submit_jobs: bool,
    /// The highest priority their jobs may ask for.
    pub max_priority: Priority,
    /// Their urgent jobs may displace running jobs that are marked preemptible.
    pub preempt: bool,
    /// May run native jobs, which execute directly on a node as that node's user. Trusted users only.
    pub native_runtime: bool,
    /// May create services at all.
    pub create_services: bool,
    /// May create services that live until they are deleted.
    pub persistent_services: bool,
    /// May expose a service on a public hostname.
    pub public_services: bool,
    /// May push images to their registry namespace.
    pub push_images: bool,
    /// May create and edit dashboards.
    pub manage_dashboards: bool,
    /// May connect their own Cloudflare zone.
    pub own_integrations: bool,

    /// The most CPU one worker or replica may ask for.
    pub max_cpu: Cpu,
    /// The most memory one worker or replica may ask for.
    pub max_memory: Memory,
    /// The most GPUs one worker or replica may ask for.
    pub max_gpu: u32,
    /// The most workers one job may have.
    pub max_workers: u32,
    /// The most replicas one service may have.
    pub max_replicas: u32,
    /// The longest a job may be allowed to run.
    pub max_runtime: DurationSecs,
    /// The longest a temporary service may live.
    pub max_temporary_ttl: DurationSecs,

    /// How many of their jobs may run at once.
    pub max_running_jobs: u32,
    /// How many of their jobs may wait in the queue.
    pub max_queued_jobs: u32,
    /// How many services they may have.
    pub max_services: u32,
    /// The node pools their work may run on. `null` is every pool.
    pub pools: Option<Vec<String>>,

    /// Compute units per ISO week. `null` is unlimited.
    pub cu_weekly: Option<Cu>,
    /// Compute units per calendar month. `null` is unlimited.
    pub cu_monthly: Option<Cu>,
    /// Total size of their images. `null` is unlimited.
    pub registry_quota: Option<Memory>,
}

impl Policy {
    /// What a role gets before any platform or per-user change.
    pub fn default_for(role: Role) -> Policy {
        match role {
            Role::Admin => Policy {
                submit_jobs: true,
                max_priority: Priority::Urgent,
                preempt: true,
                native_runtime: true,
                create_services: true,
                persistent_services: true,
                public_services: true,
                push_images: true,
                manage_dashboards: true,
                own_integrations: true,
                max_cpu: Cpu::from_millis(256_000),
                max_memory: Memory::from_gib(1024),
                max_gpu: 64,
                max_workers: 64,
                max_replicas: 32,
                max_runtime: DurationSecs(30 * 86_400),
                max_temporary_ttl: DurationSecs(7 * 86_400),
                max_running_jobs: 64,
                max_queued_jobs: 1000,
                max_services: 100,
                pools: None,
                cu_weekly: None,
                cu_monthly: None,
                registry_quota: None,
            },
            Role::Member => Policy {
                submit_jobs: true,
                max_priority: Priority::High,
                preempt: false,
                native_runtime: false,
                create_services: true,
                persistent_services: true,
                public_services: false,
                push_images: true,
                manage_dashboards: true,
                own_integrations: false,
                max_cpu: Cpu::from_millis(8000),
                max_memory: Memory::from_gib(16),
                max_gpu: 1,
                max_workers: 8,
                max_replicas: 4,
                max_runtime: DurationSecs(24 * 3600),
                max_temporary_ttl: DurationSecs(24 * 3600),
                max_running_jobs: 4,
                max_queued_jobs: 50,
                max_services: 5,
                pools: None,
                cu_weekly: Some(Cu(500.0)),
                cu_monthly: Some(Cu(1500.0)),
                registry_quota: Some(Memory::from_gib(20)),
            },
            Role::Viewer => Policy {
                submit_jobs: false,
                max_priority: Priority::Low,
                preempt: false,
                native_runtime: false,
                create_services: false,
                persistent_services: false,
                public_services: false,
                push_images: false,
                manage_dashboards: false,
                own_integrations: false,
                max_cpu: Cpu::ZERO,
                max_memory: Memory::ZERO,
                max_gpu: 0,
                max_workers: 0,
                max_replicas: 0,
                max_runtime: DurationSecs(0),
                max_temporary_ttl: DurationSecs(0),
                max_running_jobs: 0,
                max_queued_jobs: 0,
                max_services: 0,
                pools: None,
                cu_weekly: Some(Cu::ZERO),
                cu_monthly: Some(Cu::ZERO),
                registry_quota: Some(Memory::ZERO),
            },
        }
    }

    /// This policy with every field the patch sets replaced.
    #[must_use]
    pub fn with(&self, patch: &PolicyPatch) -> Policy {
        let mut p = self.clone();
        macro_rules! take {
            ($($field:ident),* $(,)?) => { $( if let Some(v) = &patch.$field { p.$field = v.clone(); } )* };
        }
        take!(
            submit_jobs,
            max_priority,
            preempt,
            native_runtime,
            create_services,
            persistent_services,
            public_services,
            push_images,
            manage_dashboards,
            own_integrations,
            max_cpu,
            max_memory,
            max_gpu,
            max_workers,
            max_replicas,
            max_runtime,
            max_temporary_ttl,
            max_running_jobs,
            max_queued_jobs,
            max_services,
            pools,
            cu_weekly,
            cu_monthly,
            registry_quota,
        );
        p
    }

    /// The limit for one window kind.
    pub fn cu_limit(&self, kind: crate::cu::WindowKind) -> Option<Cu> {
        match kind {
            crate::cu::WindowKind::Week => self.cu_weekly,
            crate::cu::WindowKind::Month => self.cu_monthly,
        }
    }

    /// True when the policy lets work run on `pool`. A node without a pool is in the pool `default`.
    pub fn allows_pool(&self, pool: &str) -> bool {
        self.pools
            .as_ref()
            .is_none_or(|pools| pools.iter().any(|p| p == pool))
    }

    /// Everything about a job spec that this policy forbids. Empty means allowed.
    ///
    /// `max_runtime` is the runtime the job will be held to: its own, or the platform default.
    pub fn check_job(&self, spec: &JobSpec, max_runtime: DurationSecs) -> Vec<Violation> {
        let mut out = Vec::new();
        let mut deny = |field: &str, code: &str, message: String| {
            out.push(Violation::new(field, code, message))
        };
        if !self.submit_jobs {
            deny(
                "",
                "jobs_not_allowed",
                "You are not allowed to submit jobs. Ask an admin for access.".into(),
            );
            return out;
        }
        if spec.priority > self.max_priority {
            deny(
                "priority",
                "priority_not_allowed",
                format!(
                    "Priority {} is above your limit of {}.",
                    spec.priority.as_str(),
                    self.max_priority.as_str()
                ),
            );
        }
        if spec.runtime == Runtime::Native && !self.native_runtime {
            deny(
                "runtime",
                "native_not_allowed",
                "You are not allowed to run native jobs. Ask an admin for access.".into(),
            );
        }
        if spec.resources.cpu > self.max_cpu {
            deny(
                "resources.cpu",
                "cpu_over_limit",
                format!(
                    "{} CPU per worker is above your limit of {}.",
                    spec.resources.cpu, self.max_cpu
                ),
            );
        }
        if spec.resources.memory > self.max_memory {
            deny(
                "resources.memory",
                "memory_over_limit",
                format!(
                    "{} memory per worker is above your limit of {}.",
                    spec.resources.memory, self.max_memory
                ),
            );
        }
        if spec.resources.gpu > self.max_gpu {
            deny(
                "resources.gpu",
                "gpu_over_limit",
                format!(
                    "{} GPUs per worker is above your limit of {}.",
                    spec.resources.gpu, self.max_gpu
                ),
            );
        }
        if spec.workers > self.max_workers {
            deny(
                "workers",
                "workers_over_limit",
                format!(
                    "{} workers is above your limit of {}.",
                    spec.workers, self.max_workers
                ),
            );
        }
        if max_runtime > self.max_runtime {
            deny(
                "max_runtime",
                "runtime_over_limit",
                format!(
                    "A runtime of {max_runtime} is above your limit of {}.",
                    self.max_runtime
                ),
            );
        }
        if let Some(pool) = &spec.pool
            && !self.allows_pool(pool)
        {
            deny(
                "pool",
                "pool_not_allowed",
                format!("You are not allowed to use the pool \"{pool}\"."),
            );
        }
        out
    }

    /// Everything about a service spec that this policy forbids. Empty means allowed.
    ///
    /// `ttl` is the lifetime a temporary service will get: its own, or the platform default.
    pub fn check_service(&self, spec: &ServiceSpec, ttl: DurationSecs) -> Vec<Violation> {
        let mut out = Vec::new();
        let mut deny = |field: &str, code: &str, message: String| {
            out.push(Violation::new(field, code, message))
        };
        if !self.create_services {
            deny(
                "",
                "services_not_allowed",
                "You are not allowed to create services. Ask an admin for access.".into(),
            );
            return out;
        }
        if spec.persistent && !self.persistent_services {
            deny(
                "persistent",
                "persistent_not_allowed",
                "You are not allowed to create persistent services. Create a temporary one, or ask an admin for access.".into(),
            );
        }
        if !spec.persistent && ttl > self.max_temporary_ttl {
            deny(
                "ttl",
                "ttl_over_limit",
                format!(
                    "A lifetime of {ttl} is above your limit of {}.",
                    self.max_temporary_ttl
                ),
            );
        }
        if spec.expose.public && !self.public_services {
            deny(
                "expose.public",
                "public_not_allowed",
                "You are not allowed to expose services publicly. Ask an admin for access.".into(),
            );
        }
        if spec.resources.cpu > self.max_cpu {
            deny(
                "resources.cpu",
                "cpu_over_limit",
                format!(
                    "{} CPU per replica is above your limit of {}.",
                    spec.resources.cpu, self.max_cpu
                ),
            );
        }
        if spec.resources.memory > self.max_memory {
            deny(
                "resources.memory",
                "memory_over_limit",
                format!(
                    "{} memory per replica is above your limit of {}.",
                    spec.resources.memory, self.max_memory
                ),
            );
        }
        if spec.resources.gpu > self.max_gpu {
            deny(
                "resources.gpu",
                "gpu_over_limit",
                format!(
                    "{} GPUs per replica is above your limit of {}.",
                    spec.resources.gpu, self.max_gpu
                ),
            );
        }
        if spec.replicas > self.max_replicas {
            deny(
                "replicas",
                "replicas_over_limit",
                format!(
                    "{} replicas is above your limit of {}.",
                    spec.replicas, self.max_replicas
                ),
            );
        }
        if let Some(pool) = &spec.pool
            && !self.allows_pool(pool)
        {
            deny(
                "pool",
                "pool_not_allowed",
                format!("You are not allowed to use the pool \"{pool}\"."),
            );
        }
        out
    }
}

/// Overrides of single [`Policy`] fields. A missing field inherits; for the fields that can be
/// unlimited, an explicit `null` means "unlimited" and is different from missing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_jobs: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_priority: Option<Priority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preempt: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_runtime: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_services: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent_services: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_services: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manage_dashboards: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_integrations: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cpu: Option<Cpu>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory: Option<Memory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_gpu: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_workers: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_replicas: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runtime: Option<DurationSecs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_temporary_ttl: Option<DurationSecs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_running_jobs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_queued_jobs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_services: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub pools: Option<Option<Vec<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub cu_weekly: Option<Option<Cu>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub cu_monthly: Option<Option<Cu>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub registry_quota: Option<Option<Memory>>,
}

impl PolicyPatch {
    pub fn is_empty(&self) -> bool {
        *self == PolicyPatch::default()
    }
}

/// Tells a missing field (`None`) from an explicit `null` (`Some(None)`).
mod nullable {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(
        v: &Option<Option<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::JobSpec;
    use crate::resources::Resources;

    #[test]
    fn patch_overrides_only_what_it_sets() {
        let base = Policy::default_for(Role::Member);
        let patch: PolicyPatch = serde_json::from_str(
            r#"{"max_priority": "urgent", "cu_weekly": 900, "cu_monthly": null}"#,
        )
        .unwrap();
        let p = base.with(&patch);
        assert_eq!(p.max_priority, Priority::Urgent);
        assert_eq!(p.cu_weekly, Some(Cu(900.0)));
        assert_eq!(p.cu_monthly, None, "an explicit null means unlimited");
        assert_eq!(p.max_cpu, base.max_cpu);
        assert_eq!(
            p.registry_quota, base.registry_quota,
            "a missing field inherits"
        );
    }

    #[test]
    fn patch_round_trips_null_and_missing() {
        let patch: PolicyPatch =
            serde_json::from_str(r#"{"cu_monthly": null, "pools": ["gpu"]}"#).unwrap();
        assert_eq!(patch.cu_monthly, Some(None));
        assert_eq!(patch.cu_weekly, None);
        let json = serde_json::to_string(&patch).unwrap();
        assert_eq!(json, r#"{"pools":["gpu"],"cu_monthly":null}"#);
        assert_eq!(serde_json::from_str::<PolicyPatch>(&json).unwrap(), patch);
        assert!(PolicyPatch::default().is_empty());
        assert!(!patch.is_empty());
        assert!(serde_json::from_str::<PolicyPatch>(r#"{"max_cpus": 2}"#).is_err());
    }

    #[test]
    fn member_policy_checks_a_job() {
        let policy = Policy::default_for(Role::Member);
        let mut spec = JobSpec::new("train", "ada/train:1", Resources::new(2000, 4096, 0));
        assert!(
            policy
                .check_job(&spec, DurationSecs::from_hours(2))
                .is_empty()
        );

        spec.priority = Priority::Urgent;
        spec.resources = Resources::new(64_000, 4096, 0);
        spec.runtime = Runtime::Native;
        let codes: Vec<_> = policy
            .check_job(&spec, DurationSecs::from_hours(48))
            .into_iter()
            .map(|v| v.code)
            .collect();
        assert_eq!(
            codes,
            [
                "priority_not_allowed",
                "native_not_allowed",
                "cpu_over_limit",
                "runtime_over_limit"
            ]
        );
    }

    #[test]
    fn viewer_cannot_submit() {
        let policy = Policy::default_for(Role::Viewer);
        let spec = JobSpec::new("train", "ada/train:1", Resources::new(100, 64, 0));
        let v = policy.check_job(&spec, DurationSecs(60));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].code, "jobs_not_allowed");
    }

    #[test]
    fn pools() {
        let mut policy = Policy::default_for(Role::Member);
        assert!(policy.allows_pool("anything"));
        policy.pools = Some(vec!["default".into()]);
        assert!(policy.allows_pool("default"));
        assert!(!policy.allows_pool("gpu"));
    }

    #[test]
    fn roles_parse() {
        assert_eq!("admin".parse::<Role>().unwrap(), Role::Admin);
        assert!("owner".parse::<Role>().is_err());
        assert_eq!(serde_json::to_string(&Role::Viewer).unwrap(), "\"viewer\"");
    }
}
