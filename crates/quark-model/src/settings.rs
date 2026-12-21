//! Platform settings: what an admin can tune without redeploying.

use serde::{Deserialize, Serialize};

use crate::cu::CuWeights;
use crate::policy::{Policy, Role};
use crate::resources::{DurationSecs, Resources};

/// The default policy of each role.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RolePolicies {
    pub admin: Policy,
    pub member: Policy,
    pub viewer: Policy,
}

impl Default for RolePolicies {
    fn default() -> Self {
        RolePolicies {
            admin: Policy::default_for(Role::Admin),
            member: Policy::default_for(Role::Member),
            viewer: Policy::default_for(Role::Viewer),
        }
    }
}

impl RolePolicies {
    pub fn for_role(&self, role: Role) -> &Policy {
        match role {
            Role::Admin => &self.admin,
            Role::Member => &self.member,
            Role::Viewer => &self.viewer,
        }
    }
}

/// How the queue decides what runs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueSettings {
    /// Let a job further back start early when that cannot delay any job ahead of it.
    pub backfill: bool,
    /// Let urgent jobs of users who may preempt stop preemptible jobs of lower priority.
    pub preemption: bool,
}

impl Default for QueueSettings {
    fn default() -> Self {
        QueueSettings {
            backfill: true,
            preemption: false,
        }
    }
}

/// Defaults applied to specs that leave a field out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    /// The runtime a job is held to when it names none.
    pub job_max_runtime: DurationSecs,
    /// Retries of a failed attempt when a job names none.
    pub job_retries: u32,
    /// The lifetime of a temporary service that names none.
    pub service_ttl: DurationSecs,
    /// Held back on every node that has no reserve of its own.
    pub node_reserve: Resources,
    /// How long finished jobs' logs are kept.
    pub log_retention: DurationSecs,
}

impl Default for Defaults {
    fn default() -> Self {
        Defaults {
            job_max_runtime: DurationSecs::from_hours(4),
            job_retries: 0,
            service_ttl: DurationSecs::from_hours(1),
            node_reserve: Resources::new(1000, 2048, 0),
            log_retention: DurationSecs(30 * 86_400),
        }
    }
}

/// Everything an admin can change at runtime.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default)]
    pub cu: CuWeights,
    #[serde(default)]
    pub roles: RolePolicies,
    #[serde(default)]
    pub queue: QueueSettings,
    #[serde(default)]
    pub defaults: Defaults,
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        self.cu.validate()?;
        if self.defaults.job_max_runtime.secs() == 0 {
            return Err("The default job runtime must be above zero.".into());
        }
        if self.defaults.service_ttl.secs() < 60 {
            return Err("The default service lifetime must be at least one minute.".into());
        }
        Ok(())
    }
}

/// What a server says about itself. Anyone may ask, signed in or not: the name, the version, the
/// setup state, the address and the features are for everyone, while the registry's and the
/// gateway's addresses are left empty for a caller who is not signed in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    /// Always `quark`.
    pub name: String,
    pub version: String,
    /// No admin exists yet: the first visitor with the setup token creates one.
    pub setup_required: bool,
    /// The address of the dashboard and API, as people reach it.
    pub base_url: String,
    pub registry: RegistryInfo,
    pub gateway: GatewayInfo,
    pub features: Features,
}

/// Where images go and where the cluster pulls them from. Both hosts are empty for a caller who
/// is not signed in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryInfo {
    /// Architectures available to the signed-in caller, for push preflight.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub architectures: Vec<String>,
    /// The host people push to, for `docker login` and image names: `<push_host>/<user>/<repo>:<tag>`.
    pub push_host: String,
    /// The host the cluster's nodes pull from. Quark rewrites registry shorthand to it.
    pub pull_host: String,
    /// The push host speaks plain HTTP, so Docker needs it listed as an insecure registry.
    pub insecure: bool,
}

/// How services are reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayInfo {
    /// The private address pattern, with `{label}` standing for `<service>-<owner>`. Empty when the
    /// platform has no private gateway address, and for a caller who is not signed in.
    pub private_url: String,
    /// Private gateway port range, when configured and signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<String>,
    /// Domains public services can be published on, one per ready integration the caller may use.
    pub public_domains: Vec<String>,
}

/// Optional parts that are switched on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Features {
    /// The in-house OCI registry is mounted.
    #[serde(default)]
    pub registry: bool,
    /// Metrics queries and dashboards are available.
    pub metrics: bool,
    /// Grafana is embedded.
    pub grafana: bool,
    /// A platform-wide Cloudflare integration is ready.
    pub public_services: bool,
    /// Native jobs can run on at least one node.
    pub native_runtime: bool,
    /// The server can send email: invites, password resets and confirmations go by mail.
    #[serde(default)]
    pub email: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_valid_and_round_trip() {
        let s = Settings::default();
        assert!(s.validate().is_ok());
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        assert_eq!(
            serde_json::from_str::<Settings>("{}").unwrap(),
            s,
            "every section has a default"
        );
    }

    #[test]
    fn settings_validate_their_parts() {
        let mut s = Settings::default();
        s.cu.cpu_core = -1.0;
        assert!(s.validate().is_err());
        let mut s = Settings::default();
        s.defaults.service_ttl = DurationSecs(5);
        assert!(s.validate().is_err());
    }

    #[test]
    fn role_policies_pick_by_role() {
        let r = RolePolicies::default();
        assert!(r.for_role(Role::Admin).native_runtime);
        assert!(!r.for_role(Role::Member).native_runtime);
        assert!(!r.for_role(Role::Viewer).submit_jobs);
    }
}
