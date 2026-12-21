//! The shapes Cloudflare's API sends and takes, limited to the fields Quark uses.
//!
//! Field names follow the API reference at developers.cloudflare.com/api. Fields Quark does not
//! read are left out on the way in; on the way out, tunnel configurations keep every field they
//! came with (see [`TunnelConfig`]) so that replacing the ingress never drops settings someone
//! made by hand.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// An API token. Its value never appears in `Debug` output, errors or logs.
#[derive(Clone)]
pub struct ApiToken(String);

impl ApiToken {
    /// Wraps a token's value. Surrounding whitespace, common when pasting, is dropped.
    pub fn new(value: impl Into<String>) -> ApiToken {
        ApiToken(value.into().trim().to_string())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiToken(<redacted>)")
    }
}

/// The token a tunnel connector (`cloudflared tunnel run --token ...`) runs with. Secret: it lets
/// anyone run a connector for the tunnel.
#[derive(Clone, PartialEq, Eq)]
pub struct TunnelToken(String);

impl TunnelToken {
    /// The value, to hand to the connector. Keep it out of logs.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TunnelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TunnelToken(<redacted>)")
    }
}

impl From<String> for TunnelToken {
    fn from(s: String) -> Self {
        TunnelToken(s)
    }
}

/// Whether a token may be used, from the verify endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenStatus {
    Active,
    Disabled,
    Expired,
    #[serde(other)]
    Unknown,
}

/// Who a token belongs to: a user's token or an account-owned token. They are verified at
/// different endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenOwner {
    User,
    Account,
}

/// What the verify endpoint says about a token.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TokenInfo {
    pub id: String,
    pub status: TokenStatus,
    #[serde(default)]
    pub expires_on: Option<DateTime<Utc>>,
    #[serde(default)]
    pub not_before: Option<DateTime<Utc>>,
    #[serde(skip, default = "user_owner")]
    pub owner: TokenOwner,
}

fn user_owner() -> TokenOwner {
    TokenOwner::User
}

/// The account a zone belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ZoneAccount {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// A DNS zone.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Zone {
    pub id: String,
    pub name: String,
    /// `active`, `pending`, `initializing` or `moved`.
    #[serde(default)]
    pub status: Option<String>,
    pub account: ZoneAccount,
}

/// How healthy a tunnel's connectors are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelStatus {
    /// Created, never run.
    Inactive,
    /// Running, but not on every connection it should have.
    Degraded,
    Healthy,
    /// Has run, but no connector is connected now.
    Down,
    #[serde(other)]
    Unknown,
}

/// A Cloudflare Tunnel (`cfd_tunnel`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Tunnel {
    pub id: String,
    pub name: String,
    pub status: TunnelStatus,
    /// `cloudflare` for a remotely managed tunnel, whose ingress lives in the API.
    #[serde(default)]
    pub config_src: Option<String>,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub deleted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub conns_active_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub conns_inactive_at: Option<DateTime<Utc>>,
}

impl Tunnel {
    /// The hostname DNS records point at to reach this tunnel.
    pub fn cname_target(&self) -> String {
        cname_target(&self.id)
    }
}

/// `<tunnel id>.cfargotunnel.com`, where proxied CNAMEs for a tunnel point.
pub fn cname_target(tunnel_id: &str) -> String {
    format!("{tunnel_id}.cfargotunnel.com")
}

/// One rule of a tunnel's ingress: requests for `hostname` (and `path`, a regular expression) go
/// to `service`. A rule without a hostname matches everything and must come last.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IngressRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    pub service: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Everything else on the rule, like `originRequest`, kept as it came.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl IngressRule {
    /// A rule sending `hostname` to `service`.
    pub fn to(hostname: impl Into<String>, service: impl Into<String>) -> IngressRule {
        IngressRule {
            hostname: Some(hostname.into()),
            service: service.into(),
            path: None,
            other: Map::new(),
        }
    }

    /// The catch-all that answers 404 to anything no other rule matched.
    pub fn not_found() -> IngressRule {
        IngressRule {
            hostname: None,
            service: "http_status:404".into(),
            path: None,
            other: Map::new(),
        }
    }
}

/// A tunnel's configuration as stored by Cloudflare.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TunnelConfig {
    #[serde(default)]
    pub ingress: Vec<IngressRule>,
    /// Everything else, like `originRequest` and `warp-routing`, kept as it came.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// The answer of the tunnel configuration endpoints.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct TunnelConfiguration {
    #[serde(default)]
    pub tunnel_id: Option<String>,
    #[serde(default)]
    pub version: Option<u64>,
    /// Null for a tunnel that has never been configured.
    #[serde(default)]
    pub config: Option<TunnelConfig>,
}

/// One connection of a connector to a Cloudflare data centre.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TunnelConnection {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub colo_name: Option<String>,
    #[serde(default)]
    pub opened_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub origin_ip: Option<String>,
    #[serde(default)]
    pub client_version: Option<String>,
}

/// A running `cloudflared` and its connections.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Connector {
    pub id: String,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub conns: Vec<TunnelConnection>,
}

/// A DNS record, with the fields Quark reads.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DnsRecord {
    pub id: String,
    /// The full name, including the zone, in Punycode.
    pub name: String,
    #[serde(rename = "type")]
    pub record_type: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub proxied: bool,
    #[serde(default)]
    pub ttl: u32,
    #[serde(default)]
    pub comment: Option<String>,
}

/// A new DNS record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewDnsRecord {
    #[serde(rename = "type")]
    pub record_type: String,
    pub name: String,
    pub content: String,
    pub proxied: bool,
    /// 1 means automatic, which proxied records always use.
    pub ttl: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_redacted_in_debug() {
        let t = ApiToken::new("  abc-secret-123 \n");
        assert_eq!(t.expose(), "abc-secret-123");
        assert!(!format!("{t:?}").contains("abc"));
        let tt = TunnelToken::from("eyJhIjoi".to_string());
        assert!(!format!("{tt:?}").contains("eyJ"));
    }

    #[test]
    fn ingress_keeps_fields_it_does_not_know() {
        let json = r#"{"ingress":[{"hostname":"a.example.com","service":"http://x:1","originRequest":{"noTLSVerify":true}},{"service":"http_status:404"}],"warp-routing":{"enabled":false}}"#;
        let c: TunnelConfig = serde_json::from_str(json).unwrap();
        assert_eq!(c.ingress.len(), 2);
        assert!(c.ingress[0].other.contains_key("originRequest"));
        assert!(c.other.contains_key("warp-routing"));
        let back = serde_json::to_value(&c).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(json).unwrap());
        assert_eq!(
            serde_json::to_value(IngressRule::not_found()).unwrap(),
            serde_json::json!({"service": "http_status:404"})
        );
    }

    #[test]
    fn unknown_statuses_do_not_fail_parsing() {
        let s: TunnelStatus = serde_json::from_str("\"rebooting\"").unwrap();
        assert_eq!(s, TunnelStatus::Unknown);
        let s: TokenStatus = serde_json::from_str("\"active\"").unwrap();
        assert_eq!(s, TokenStatus::Active);
    }
}
