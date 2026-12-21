//! The gateway in front of Quark's services and control pages.
//!
//! The server runs two listeners from one [`Gateway`]: a private one that answers every hostname
//! Quark knows, and a public one, which the tunnel connector talks to, that answers only
//! published hostnames ([`Listener`]). Both route by the `Host` header.
//!
//! For every request the gateway resolves the hostname to a [`Route`], enforces its
//! [`Access`](quark_model::service::Access) (`open`, `password` with a sign-in page and HTTP
//! Basic, or `quark` single sign-on through the dashboard and API tokens), shows a page when there
//! is nothing to proxy (unknown, starting, stopped, suspended, expired, failed), and otherwise
//! streams the request to the service with [`Forwarder`]. Paths under `/_quark/` belong to the
//! gateway on every hostname and are never proxied. A control's hostname shows its control page
//! instead of a service.
//!
//! The gateway depends on the rest of Quark only through [`Routes`], [`Secrets`], [`Identity`]
//! and [`Controls`]; [`memory`] has in-memory versions of each.
//!
//! # What the server wires up
//!
//! - [`Gateway::serve`] on `QUARK_GATEWAY_LISTEN` with [`Listener::private`] and on
//!   `QUARK_PUBLIC_GATEWAY_LISTEN` with [`Listener::public`].
//! - [`Gateway::authorize`] at [`AUTHORIZE_PATH`] on the dashboard's address, with the query
//!   string and the signed-in username.
//! - [`Gateway::metrics_text`] appended to the server's `/metrics`.
//! - [`Forwarder::forward`] for other backends, like Grafana under `/grafana/`.

mod body;
mod control;
pub mod forward;
mod gateway;
mod limiter;
pub mod memory;
mod metrics;
mod pages;
mod sign;
mod traits;

pub use body::{BoxError, GatewayBody, IdleTimeout, IdleTimeoutBody};
pub use control::{allowed as allowed_actions, applicable as applicable_actions};
pub use forward::{
    ClientInfo, ForwardError, ForwardOptions, Forwarder, ForwarderConfig, PathMode, Upstream,
};
pub use gateway::{
    AUTHORIZE_PATH, COOKIE_PLAIN, COOKIE_SECURE, ConfigError, ConnInfo, Gateway, GatewayConfig,
    Listener, PROBE_PATH, QUARK_COOKIE_PREFIXES, USER_HEADER, normalize_host,
};
pub use limiter::LoginLimit;
pub use traits::{
    Actor, ControlTarget, Controls, Identity, LookupError, OwnSite, PortRoutes, Pressed, Route,
    RouteTarget, Routes, SecretValue, Secrets, TargetState, TrustedPeers, UpstreamAddr, Via,
};
