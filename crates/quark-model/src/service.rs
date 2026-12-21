//! Services: workloads that keep running and answer requests.
//!
//! A service is temporary unless it says otherwise: it gets a lifetime, is torn down when that
//! runs out, and is the cheap way to put something in front of other people for an hour. A
//! persistent service lives until someone deletes it. Either kind is reached through Quark's
//! gateway, which is where access control and expiry are enforced.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Violation;
use crate::ids::validate_name;
use crate::job::{
    CuInfo, MetricsSpec, SecretRef, VolumeMount, validate_image, validate_workload_basics,
};
use crate::resources::{DurationSecs, Resources};

/// Who may open a service's URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Access {
    /// People signed in to Quark: the owner, admins and the listed users. The default.
    Quark {
        /// Usernames allowed besides the owner and admins.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        users: Vec<String>,
    },
    /// Anyone who knows the password. It is read from one of the owner's secrets, never written in a spec.
    Password {
        /// The name of the secret that holds the password.
        secret: String,
    },
    /// Anyone who can reach the URL.
    Open,
}

impl Default for Access {
    fn default() -> Self {
        Access::Quark { users: Vec::new() }
    }
}

/// How a service is reached from outside the cluster.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expose {
    /// Also publish it on a public hostname, through a Cloudflare integration. Without this the
    /// service is only reachable on the platform's private gateway address.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
    /// A full hostname to publish on instead of the generated one. It must belong to a zone of an
    /// integration the owner may use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(default)]
    pub access: Access,
}

impl Expose {
    /// What is wrong with it, for a service or a control alike. Fields are named from the spec
    /// that holds it, like `expose.hostname`.
    pub fn validate(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        if let Some(host) = &self.hostname {
            if !self.public {
                out.push(Violation::new(
                    "expose.hostname",
                    "hostname_needs_public",
                    "A custom hostname is only used when expose.public is true.",
                ));
            }
            if !is_hostname(host) {
                out.push(Violation::new(
                    "expose.hostname",
                    "invalid_hostname",
                    format!("\"{host}\" is not a hostname like demo.example.com."),
                ));
            }
        }
        match &self.access {
            Access::Password { secret } => {
                if let Err(e) = validate_name("secret name", secret) {
                    out.push(Violation::new(
                        "expose.access.secret",
                        "invalid_name",
                        e.to_string(),
                    ));
                }
            }
            Access::Quark { users } => {
                for (i, u) in users.iter().enumerate() {
                    if crate::ids::validate_username(u).is_err() {
                        out.push(Violation::new(
                            format!("expose.access.users[{i}]"),
                            "invalid_name",
                            format!("\"{u}\" is not a username."),
                        ));
                    }
                }
            }
            Access::Open => {}
        }
        out
    }
}

/// How the gateway decides a replica is ready for traffic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthCheck {
    /// An HTTP path that answers 2xx or 3xx when the replica is ready.
    pub path: String,
}

/// What to serve. Quark builds the deployment, the service and the route from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceSpec {
    /// Unique among the owner's services. Becomes part of the hostname: `<name>-<owner>`.
    pub name: String,
    /// `<user>/<repo>:<tag>` names an image in Quark's registry; anything with a registry host is pulled from there.
    pub image: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<SecretRef>,
    /// The port the container listens on for HTTP.
    pub port: u16,
    #[serde(default = "one")]
    pub replicas: u32,
    /// What each replica gets.
    pub resources: Resources,
    /// Keep it until it is deleted. Needs the `persistent_services` permission.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub persistent: bool,
    /// How long a temporary service lives. Defaults to the platform's setting (one hour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<DurationSecs>,
    #[serde(default)]
    pub expose: Expose,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<MetricsSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<VolumeMount>,
    /// Run only on this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Run only on nodes of this pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// The pipeline this service belongs to. Set by `apply`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
}

fn one() -> u32 {
    1
}

impl ServiceSpec {
    /// A minimal temporary service. Everything else takes its default.
    pub fn new(
        name: impl Into<String>,
        image: impl Into<String>,
        port: u16,
        resources: Resources,
    ) -> ServiceSpec {
        ServiceSpec {
            name: name.into(),
            image: image.into(),
            command: Vec::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            secrets: Vec::new(),
            port,
            replicas: 1,
            resources,
            persistent: false,
            ttl: None,
            expose: Expose::default(),
            health: None,
            metrics: None,
            volumes: Vec::new(),
            node: None,
            pool: None,
            labels: BTreeMap::new(),
            pipeline: None,
        }
    }

    /// Resources of all replicas together.
    pub fn total_resources(&self) -> Resources {
        self.resources.times(self.replicas)
    }

    /// Everything wrong with the spec on its own, before policy or capacity. Empty means well formed.
    pub fn validate(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        if let Err(e) = validate_name("service name", &self.name) {
            out.push(Violation::new("name", "invalid_name", e.to_string()));
        }
        if self.image.trim().is_empty() {
            out.push(Violation::new(
                "image",
                "image_required",
                "A service needs an image.",
            ));
        } else {
            out.extend(validate_image("image", &self.image));
        }
        out.extend(validate_workload_basics(
            &self.resources,
            &self.env,
            &self.secrets,
            self.metrics.as_ref(),
            &self.volumes,
            &self.labels,
        ));
        if self.port == 0 {
            out.push(Violation::new(
                "port",
                "invalid_port",
                "port must be between 1 and 65535.",
            ));
        }
        if self.replicas == 0 {
            out.push(Violation::new(
                "replicas",
                "invalid_replicas",
                "A service needs at least one replica. Stop it instead of scaling to zero.",
            ));
        }
        if self.persistent && self.ttl.is_some() {
            out.push(Violation::new(
                "ttl",
                "ttl_on_persistent",
                "A persistent service has no ttl. Remove one of the two.",
            ));
        }
        if let Some(ttl) = self.ttl
            && ttl.secs() < 60
        {
            out.push(Violation::new(
                "ttl",
                "invalid_ttl",
                "ttl must be at least one minute, like 30m or 1h.",
            ));
        }
        if let Some(h) = &self.health
            && !h.path.starts_with('/')
        {
            out.push(Violation::new(
                "health.path",
                "invalid_path",
                "health.path must start with a slash.",
            ));
        }
        out.extend(self.expose.validate());
        if let Some(p) = &self.pipeline
            && let Err(e) = validate_name("pipeline name", p)
        {
            out.push(Violation::new("pipeline", "invalid_name", e.to_string()));
        }
        out
    }
}

/// True for a lowercase DNS name with at least two labels.
pub fn is_hostname(s: &str) -> bool {
    let labels: Vec<&str> = s.split('.').collect();
    s.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// Where a service is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    /// Waiting for room on a node, or for its replicas to come up.
    Deploying,
    /// Every replica is ready.
    Running,
    /// Some replicas are ready, some are not.
    Degraded,
    /// Stopped by its owner. It keeps its name and URL and can be started again.
    Stopped,
    /// Stopped by the platform because its owner ran out of compute units. It restarts when the window rolls over.
    Suspended,
    /// A temporary service past its lifetime. Its workload is gone; the record stays for a while.
    Expired,
    /// It cannot run as specified. `reason` says why.
    Failed,
}

impl ServiceState {
    pub const ALL: [ServiceState; 7] = [
        ServiceState::Deploying,
        ServiceState::Running,
        ServiceState::Degraded,
        ServiceState::Stopped,
        ServiceState::Suspended,
        ServiceState::Expired,
        ServiceState::Failed,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            ServiceState::Deploying => "deploying",
            ServiceState::Running => "running",
            ServiceState::Degraded => "degraded",
            ServiceState::Stopped => "stopped",
            ServiceState::Suspended => "suspended",
            ServiceState::Expired => "expired",
            ServiceState::Failed => "failed",
        }
    }

    /// The service holds resources and is charged for them.
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            ServiceState::Deploying | ServiceState::Running | ServiceState::Degraded
        )
    }
}

impl std::str::FromStr for ServiceState {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ServiceState::ALL
            .into_iter()
            .find(|st| st.as_str() == s)
            .ok_or_else(|| format!("unknown service state \"{s}\""))
    }
}

/// One address a service answers on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceUrl {
    pub url: String,
    /// True for a public hostname; false for the platform's private gateway address.
    pub public: bool,
}

/// A service as the API returns it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    /// The owner's username.
    pub owner: String,
    /// The owner's profile picture, when they have one. See `User::avatar_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_avatar_url: Option<String>,
    pub spec: ServiceSpec,
    pub state: ServiceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub ready_replicas: u32,
    pub urls: Vec<ServiceUrl>,
    /// The address other workloads in the cluster use: `<name>.<namespace>.svc.cluster.local:<port>`.
    pub internal_address: String,
    /// The image after resolving registry shorthand.
    pub image: String,
    /// When a temporary service is torn down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    pub cu: CuInfo,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// The dashboard page for this service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Changes to a service. Anything that changes the pod rolls out new replicas.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServicePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Resources>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expose: Option<Expose>,
    /// Push a temporary service's expiry this far from now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extend: Option<DurationSecs>,
    /// Turn a temporary service into a persistent one, or back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent: Option<bool>,
}

/// A small page of buttons for chosen jobs and services, served by the gateway behind its own
/// access rule. It lets someone without a Quark account stop, start or restart exactly those
/// workloads and nothing else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlSpec {
    /// Unique among the owner's controls. Becomes part of the hostname: `<name>-<owner>`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Job ids, or in a manifest the names of jobs in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<String>,
    /// Service ids, or in a manifest the names of services in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    /// What the page may do. Defaults to every action that applies to its targets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ControlAction>,
    #[serde(default)]
    pub expose: Expose,
    /// Remove the page after this long. Without it the page stays until deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<DurationSecs>,
}

impl ControlSpec {
    pub fn validate(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        if let Err(e) = validate_name("control name", &self.name) {
            out.push(Violation::new("name", "invalid_name", e.to_string()));
        }
        if self.jobs.is_empty() && self.services.is_empty() {
            out.push(Violation::new(
                "",
                "no_targets",
                "A control needs at least one job or service to act on.",
            ));
        }
        if matches!(self.expose.access, Access::Open) {
            out.push(Violation::new(
                "expose.access",
                "open_control",
                "A control cannot be open to everyone. Protect it with a password or Quark sign-in.",
            ));
        }
        // A control's hostname and access list are held to what a service's are.
        out.extend(self.expose.validate());
        out
    }
}

/// Something a control page may do to its targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    /// Start a stopped service, or submit a finished job again.
    Start,
    /// Stop a service, or cancel a job.
    Stop,
    /// Restart a service's replicas.
    Restart,
    /// Show the last lines of the logs.
    Logs,
}

/// A control as the API returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    pub id: String,
    pub owner: String,
    /// The owner's profile picture, when they have one. See `User::avatar_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_avatar_url: Option<String>,
    pub spec: ControlSpec,
    pub urls: Vec<ServiceUrl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> ServiceSpec {
        ServiceSpec::new("demo", "ada/demo:1", 8080, Resources::new(500, 512, 0))
    }

    #[test]
    fn minimal_spec_is_valid_temporary_and_private() {
        let s = spec();
        assert!(s.validate().is_empty(), "{:?}", s.validate());
        assert!(!s.persistent);
        assert!(!s.expose.public);
        assert_eq!(s.expose.access, Access::Quark { users: vec![] });
    }

    #[test]
    fn reads_from_yaml_with_access_modes() {
        let yaml = "name: demo\nimage: ada/demo:1\nport: 8080\nresources: {cpu: 500m, memory: 512Mi}\nttl: 1h\nexpose:\n  public: true\n  access: {mode: password, secret: demo-password}\n";
        let s: ServiceSpec = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(s.ttl, Some(DurationSecs(3600)));
        assert!(s.expose.public);
        assert_eq!(
            s.expose.access,
            Access::Password {
                secret: "demo-password".into()
            }
        );
        assert!(s.validate().is_empty());
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<ServiceSpec>(&json).unwrap(), s);

        let open: Access = serde_json::from_str(r#"{"mode":"open"}"#).unwrap();
        assert_eq!(open, Access::Open);
        assert!(
            serde_json::from_str::<Access>(r#"{"mode":"password","password":"hunter2"}"#).is_err(),
            "passwords are never inline"
        );
    }

    #[test]
    fn validation_names_each_problem() {
        let mut s = spec();
        s.port = 0;
        s.replicas = 0;
        s.persistent = true;
        s.ttl = Some(DurationSecs(3600));
        s.expose.hostname = Some("Not A Host".into());
        s.health = Some(HealthCheck {
            path: "healthz".into(),
        });
        let codes: Vec<String> = s.validate().into_iter().map(|v| v.code).collect();
        for code in [
            "invalid_port",
            "invalid_replicas",
            "ttl_on_persistent",
            "hostname_needs_public",
            "invalid_hostname",
            "invalid_path",
        ] {
            assert!(
                codes.iter().any(|c| c == code),
                "missing {code} in {codes:?}"
            );
        }
    }

    #[test]
    fn hostnames() {
        assert!(is_hostname("demo.example.com"));
        assert!(is_hostname("a-b.example.co"));
        assert!(!is_hostname("localhost"));
        assert!(!is_hostname("Demo.example.com"));
        assert!(!is_hostname("-a.example.com"));
        assert!(!is_hostname("a..example.com"));
    }

    #[test]
    fn controls_must_be_protected_and_have_targets() {
        let mut c = ControlSpec {
            name: "train-control".into(),
            title: None,
            jobs: vec![],
            services: vec![],
            actions: vec![],
            expose: Expose {
                public: true,
                hostname: None,
                access: Access::Open,
            },
            ttl: None,
        };
        let codes: Vec<String> = c.validate().into_iter().map(|v| v.code).collect();
        assert_eq!(codes, ["no_targets", "open_control"]);
        c.jobs.push("train".into());
        c.expose.access = Access::Password {
            secret: "control-password".into(),
        };
        assert!(c.validate().is_empty());
    }

    #[test]
    fn a_control_is_exposed_by_the_rules_of_a_service() {
        let mut c = ControlSpec {
            name: "panel".into(),
            title: None,
            jobs: vec!["train".into()],
            services: vec![],
            actions: vec![],
            expose: Expose::default(),
            ttl: None,
        };
        assert!(c.validate().is_empty());
        let codes =
            |c: &ControlSpec| -> Vec<String> { c.validate().into_iter().map(|v| v.code).collect() };
        // A hostname without `public` is never used, and one that is not a name is refused.
        c.expose.hostname = Some("panel.example.com".into());
        assert_eq!(codes(&c), ["hostname_needs_public"]);
        c.expose.public = true;
        assert!(c.validate().is_empty());
        for bad in [
            "*.x.example.com",
            ".example.com",
            "a b/c?.example.com",
            "Panel.example.com",
        ] {
            c.expose.hostname = Some(bad.into());
            assert_eq!(codes(&c), ["invalid_hostname"], "{bad}");
        }
        c.expose.hostname = None;
        c.expose.access = Access::Quark {
            users: vec!["grace".into(), "Not A User".into()],
        };
        let v = c.validate();
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].field, "expose.access.users[1]");
    }

    #[test]
    fn states() {
        for st in ServiceState::ALL {
            assert_eq!(st.as_str().parse::<ServiceState>().unwrap(), st);
        }
        assert!(ServiceState::Degraded.is_active());
        assert!(!ServiceState::Suspended.is_active());
    }
}
