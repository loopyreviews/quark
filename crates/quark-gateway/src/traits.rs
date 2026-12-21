//! What the gateway needs from the rest of Quark, as four small traits.
//!
//! The server implements them over its store and the cluster; [`crate::memory`] implements them
//! in memory for tests and development. Every method may fail with a [`LookupError`], which the
//! gateway answers with a 503 page rather than guessing.

use std::fmt;
use std::net::IpAddr;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use http::{Request, Response};
use quark_model::job::JobState;
use quark_model::service::{Access, ControlAction, ServiceState};

use crate::body::GatewayBody;
use crate::forward::ClientInfo;
use crate::gateway::Listener;

/// The store or another part of Quark did not answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct LookupError(pub String);

impl LookupError {
    pub fn new(message: impl Into<String>) -> LookupError {
        LookupError(message.into())
    }
}

/// Where a service's traffic goes inside the cluster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpstreamAddr {
    pub host: String,
    pub port: u16,
}

/// What a hostname leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteTarget {
    /// A service, proxied to its upstream while it runs.
    Service {
        upstream: UpstreamAddr,
        state: ServiceState,
    },
    /// A control page, rendered by the gateway itself.
    Control {
        title: Option<String>,
        /// What its buttons may do, fixed when it was created. Empty means every action that
        /// applies to its targets.
        actions: Vec<ControlAction>,
    },
}

/// A hostname's route, as the server resolves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// The service's or control's id.
    pub id: String,
    pub name: String,
    /// The owner's username.
    pub owner: String,
    /// The hostname is published through a tunnel. Only published hostnames are answered on the
    /// public listener.
    pub published: bool,
    pub access: Access,
    /// When a temporary service or control runs out. From then on the gateway shows the
    /// expired page.
    pub expires_at: Option<DateTime<Utc>>,
    pub target: RouteTarget,
}

impl Route {
    /// `service` or `control`, the `quark_kind` of its metrics.
    pub fn kind(&self) -> &'static str {
        match self.target {
            RouteTarget::Service { .. } => "service",
            RouteTarget::Control { .. } => "control",
        }
    }
}

/// Resolves hostnames to routes.
#[async_trait]
pub trait Routes: Send + Sync {
    /// The route for a hostname: lowercase, without a port or a trailing dot. `None` when Quark
    /// knows no such hostname.
    async fn resolve(&self, host: &str) -> Result<Option<Route>, LookupError>;
}

/// A secret's value. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(Vec<u8>);

impl SecretValue {
    pub fn new(value: impl Into<Vec<u8>>) -> SecretValue {
        SecretValue(value.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(<redacted>)")
    }
}

/// Reads the owners' secrets, for password access.
#[async_trait]
pub trait Secrets: Send + Sync {
    /// The value of the owner's secret of this name, or `None` when there is no such secret.
    async fn secret(&self, owner: &str, name: &str) -> Result<Option<SecretValue>, LookupError>;
}

/// Answers who someone is and what they may open.
#[async_trait]
pub trait Identity: Send + Sync {
    /// The username behind an API token (`qk_...`), or `None` when the token is unknown,
    /// revoked or its user disabled.
    async fn user_for_token(&self, token: &str) -> Result<Option<String>, LookupError>;

    /// Whether this user may open the route: the owner, an admin, or someone on its access
    /// list. An empty list shares with nobody else.
    async fn may_use(&self, username: &str, route: &Route) -> Result<bool, LookupError>;
}

/// The kind and state of one thing a control page acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetState {
    Job(JobState),
    Service(ServiceState),
}

/// One job or service shown on a control page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlTarget {
    pub id: String,
    pub name: String,
    pub state: TargetState,
    /// A short line about it, like `2 of 2 replicas ready` or `exit code 137`.
    pub detail: Option<String>,
}

/// How the person who pressed a button got in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// Signed in to Quark through the dashboard.
    Quark,
    /// An API token in an `Authorization` header.
    Token,
    /// The control's password.
    Password,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Via::Quark => "quark",
            Via::Token => "token",
            Via::Password => "password",
        }
    }
}

/// Who pressed a button on a control page, for the audit log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    /// The Quark user, when they signed in as one. `None` for password access.
    pub user: Option<String>,
    pub via: Via,
    pub client_ip: IpAddr,
}

/// What a press of a button did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pressed {
    /// A sentence saying what happened, like `Stopping train.`.
    pub message: String,
    /// The target the control looks after from now on: the one pressed, or the new job when a
    /// job that was over is run again.
    pub target: String,
}

/// A control page's targets and what its buttons do.
#[async_trait]
pub trait Controls: Send + Sync {
    /// The control's targets with their current state, in the order the page shows them.
    async fn targets(&self, control_id: &str) -> Result<Vec<ControlTarget>, LookupError>;

    /// Does one action to one target, recording `actor` in the audit log. The gateway has
    /// already checked the control allows the action and that the target is one of its own.
    /// Returns what happened and which target the page shows for it now; a refusal is an `Err`
    /// whose sentence is shown on the page.
    async fn perform(
        &self,
        control_id: &str,
        target_id: &str,
        action: ControlAction,
        actor: &Actor,
    ) -> Result<Pressed, LookupError>;

    /// The last `lines` lines of a target's log.
    async fn log_tail(
        &self,
        control_id: &str,
        target_id: &str,
        lines: usize,
    ) -> Result<String, LookupError>;
}

/// Decides whose forwarding headers (`X-Forwarded-For`, `X-Forwarded-Proto`,
/// `CF-Connecting-IP`) to believe on a listener that takes them. Anyone else's are ignored and
/// the visitor is the peer itself.
pub trait TrustedPeers: Send + Sync {
    /// Whether a connection from `peer` comes from a proxy whose headers are true for a request
    /// to `host` (lowercase, without a port). A proxy may be believed for some hostnames only:
    /// one that a tenant controls says who visits that tenant's own names and nobody else's.
    fn trusted(&self, peer: IpAddr, host: &str) -> bool;
}

/// Routing by port, for installations without wildcard DNS: each route also holds one port of a
/// range, the gateway listens on every port of it, and a request on a port is for the route that
/// holds it, whatever its `Host` says.
pub trait PortRoutes: Send + Sync {
    /// The host people use with the ports: the dashboard's.
    fn host(&self) -> &str;
    /// The hostname of the route holding `port`. `None` for a port no route holds.
    fn hostname(&self, port: u16) -> Option<String>;
    /// The port `hostname` holds, if any.
    fn port(&self, hostname: &str) -> Option<u16>;
}

/// Quark's own address, which the gateway answers by handing the request to Quark itself
/// instead of to a service: one route at the edge then carries the dashboard and the API too.
#[async_trait]
pub trait OwnSite: Send + Sync {
    /// Whether `host` (lowercase, without a port) is Quark's own on this listener now.
    fn answers(&self, host: &str, listener: Listener) -> bool;

    /// Answers one request, passed on untouched: cookies, `Authorization`, upgrades and all.
    /// `client` is the visitor as the gateway decided it, after weighing forwarding headers.
    async fn handle(&self, req: Request<GatewayBody>, client: ClientInfo) -> Response<GatewayBody>;
}
