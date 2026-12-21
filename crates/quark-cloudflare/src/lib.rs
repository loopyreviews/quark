//! Cloudflare, as Quark uses it: a typed client for the API calls that publish services through
//! a remotely managed tunnel, a check that says what a token is missing, and a reconciler that
//! makes the tunnel's ingress and the zone's DNS match what Quark publishes.
//!
//! The crate knows nothing else about Quark. The server stores the integration, runs the
//! tunnel's connector with the token from [`Client::tunnel_token`], and calls [`reconcile`]
//! whenever the set of published hostnames changes.
//!
//! # API calls and where they are documented
//!
//! All paths are under `https://api.cloudflare.com/client/v4`. Each was checked against the
//! reference at `developers.cloudflare.com/api/resources/...`:
//!
//! | Call | Endpoint | Permission |
//! |---|---|---|
//! | [`Client::verify_token`] | `GET /user/tokens/verify`, then `GET /accounts/{account_id}/tokens/verify` | any valid token |
//! | [`Client::find_zone`] | `GET /zones?name=&account.id=` | Zone · Zone · Read |
//! | [`Client::list_tunnels`] | `GET /accounts/{account_id}/cfd_tunnel?is_deleted=false&name=` | Cloudflare Tunnel · Read |
//! | [`Client::create_tunnel`] | `POST /accounts/{account_id}/cfd_tunnel` with `config_src: cloudflare` | Cloudflare Tunnel · Edit |
//! | [`Client::get_tunnel`] | `GET /accounts/{account_id}/cfd_tunnel/{tunnel_id}` | Cloudflare Tunnel · Read |
//! | [`Client::tunnel_token`] | `GET /accounts/{account_id}/cfd_tunnel/{tunnel_id}/token` | Cloudflare Tunnel · Edit |
//! | [`Client::tunnel_configuration`] | `GET /accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations` | Cloudflare Tunnel · Read |
//! | [`Client::put_tunnel_configuration`] | `PUT /accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations` | Cloudflare Tunnel · Edit |
//! | [`Client::tunnel_connections`] | `GET /accounts/{account_id}/cfd_tunnel/{tunnel_id}/connections` | Cloudflare Tunnel · Read |
//! | [`Client::clean_tunnel_connections`] | `DELETE /accounts/{account_id}/cfd_tunnel/{tunnel_id}/connections` | Cloudflare Tunnel · Edit |
//! | [`Client::delete_tunnel`] | `DELETE /accounts/{account_id}/cfd_tunnel/{tunnel_id}` | Cloudflare Tunnel · Edit |
//! | [`Client::dns_records_named`] | `GET /zones/{zone_id}/dns_records?name.exact=` | DNS · Read |
//! | [`Client::dns_records_with_comment`] | `GET /zones/{zone_id}/dns_records?comment.exact=` | DNS · Read |
//! | [`Client::create_dns_record`] | `POST /zones/{zone_id}/dns_records` | DNS · Edit |
//! | [`Client::delete_dns_record`] | `DELETE /zones/{zone_id}/dns_records/{dns_record_id}` | DNS · Edit |
//!
//! A token therefore needs **Account · Cloudflare Tunnel · Edit**, **Zone · DNS · Edit** and
//! **Zone · Zone · Read** (see [`REQUIRED_PERMISSIONS`]).
//!
//! # Failures
//!
//! Every call returns [`CloudflareError`]. Rate limits (HTTP 429, honouring `Retry-After`),
//! server errors and dropped connections are retried with backoff; a create (`POST`) is only
//! sent again when it cannot have arrived, so a retry never makes a second tunnel or record. The
//! API token is never part of an error, a log line or `Debug` output.

mod check;
mod client;
mod error;
#[cfg(feature = "mock")]
pub mod mock;
mod probe;
mod reconcile;
mod types;

pub use check::{AccessCheck, AccessProblem, REQUIRED_PERMISSIONS, check_access};
pub use client::{Client, DEFAULT_BASE_URL, RetryPolicy};
pub use error::{CloudflareError, Permission, Result};
pub use probe::{PROBE_PATH, ProbeOutcome, ProbeSettings, is_internal, probe};
pub use reconcile::{
    Change, Failure, FailureKind, Publication, ReconcileReport, Warning, certificate_warning,
    reconcile, record_comment, release, teardown,
};
pub use types::{
    ApiToken, Connector, DnsRecord, IngressRule, NewDnsRecord, TokenInfo, TokenOwner, TokenStatus,
    Tunnel, TunnelConfig, TunnelConfiguration, TunnelConnection, TunnelStatus, TunnelToken, Zone,
    ZoneAccount, cname_target,
};
