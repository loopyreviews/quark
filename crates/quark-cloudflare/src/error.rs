//! Typed failures of the Cloudflare API.
//!
//! Every variant carries a sentence that can be shown to the person who set up the integration,
//! and says what to do next where there is something to do. No variant ever holds the API token:
//! errors are built from status codes and Cloudflare's own messages, never from request headers.

use std::fmt;
use std::time::Duration;

/// A permission an API token can be given, named the way Cloudflare's token editor names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Permission {
    /// Account · Cloudflare Tunnel · Edit: create, configure and delete tunnels, read their token.
    TunnelEdit,
    /// Account · Cloudflare Tunnel · Read: list tunnels, read their configuration and connections.
    /// Edit includes it.
    TunnelRead,
    /// Zone · DNS · Edit: create and delete DNS records.
    DnsEdit,
    /// Zone · DNS · Read: list DNS records. Edit includes it.
    DnsRead,
    /// Zone · Zone · Read: find the zone by its name.
    ZoneRead,
}

impl Permission {
    /// The name as it appears in Cloudflare's dashboard when creating a token.
    pub const fn dashboard_name(self) -> &'static str {
        match self {
            Permission::TunnelEdit => "Account · Cloudflare Tunnel · Edit",
            Permission::TunnelRead => "Account · Cloudflare Tunnel · Read",
            Permission::DnsEdit => "Zone · DNS · Edit",
            Permission::DnsRead => "Zone · DNS · Read",
            Permission::ZoneRead => "Zone · Zone · Read",
        }
    }

    /// What Quark needs the permission for, as the end of a sentence.
    pub const fn purpose(self) -> &'static str {
        match self {
            Permission::TunnelEdit => "to create the tunnel and set where it sends traffic",
            Permission::TunnelRead => "to read the tunnel and its connections",
            Permission::DnsEdit => "to add and remove the DNS records that point at the tunnel",
            Permission::DnsRead => "to read the zone's DNS records",
            Permission::ZoneRead => "to find the zone by its name",
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.dashboard_name())
    }
}

/// What went wrong talking to Cloudflare.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CloudflareError {
    /// The token was refused outright: wrong, revoked, expired or not yet valid.
    #[error(
        "Cloudflare did not accept the API token ({message}). Create a new token and set up the integration again."
    )]
    Unauthorized { message: String },

    /// The token is valid but may not do this.
    #[error("{}", forbidden_sentence(*.permission, .message))]
    Forbidden {
        /// The permission the call needs, when it is known.
        permission: Option<Permission>,
        message: String,
    },

    /// The thing asked for does not exist, or the token cannot see it.
    #[error("Cloudflare has no {what} ({message}).")]
    NotFound { what: String, message: String },

    /// It clashes with what is there already.
    #[error("Cloudflare refused the change because it clashes with what is there: {message}")]
    Conflict { message: String },

    /// Too many requests. Wait at least `retry_after` before trying again.
    #[error("{}", rate_limited_sentence(*.retry_after))]
    RateLimited { retry_after: Option<Duration> },

    /// Cloudflare or the network did not answer properly. Usually worth retrying later.
    #[error("Cloudflare did not answer properly: {message}. Quark will try again.")]
    Unavailable { message: String },

    /// Cloudflare refused the request as malformed. This is a bug in Quark, not something the
    /// person can fix.
    #[error("Cloudflare refused a request from Quark (HTTP {status}): {message}")]
    BadRequest { status: u16, message: String },

    /// The answer could not be read.
    #[error("Cloudflare sent an answer Quark could not read: {message}")]
    InvalidResponse { message: String },

    /// What Quark was asked to publish does not fit the zone, like a domain outside it.
    #[error("{message}")]
    Invalid { message: String },

    /// The client is configured wrongly, like a base URL that is not a URL.
    #[error("The Cloudflare client is not configured correctly: {message}")]
    Config { message: String },
}

fn forbidden_sentence(permission: Option<Permission>, message: &str) -> String {
    match permission {
        Some(p) => format!(
            "The API token is missing the permission {}, which Quark needs {}. Edit the token in Cloudflare to add it. (Cloudflare said: {message})",
            p.dashboard_name(),
            p.purpose()
        ),
        None => format!(
            "The API token may not do this. (Cloudflare said: {message}) Check the token's permissions in Cloudflare."
        ),
    }
}

fn rate_limited_sentence(retry_after: Option<Duration>) -> String {
    match retry_after {
        Some(d) => format!(
            "Cloudflare is limiting how fast Quark may call it. Quark will try again in {} seconds.",
            d.as_secs().max(1)
        ),
        None => "Cloudflare is limiting how fast Quark may call it. Quark will try again shortly."
            .to_string(),
    }
}

impl CloudflareError {
    /// The same call can succeed later without anyone changing anything.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            CloudflareError::RateLimited { .. } | CloudflareError::Unavailable { .. }
        )
    }

    /// Nothing further will work with this token, so a batch of changes should stop.
    pub fn stops_everything(&self) -> bool {
        matches!(
            self,
            CloudflareError::Unauthorized { .. }
                | CloudflareError::Forbidden { .. }
                | CloudflareError::RateLimited { .. }
        )
    }

    /// How long Cloudflare asked us to wait, for a rate limit.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            CloudflareError::RateLimited { retry_after } => *retry_after,
            _ => None,
        }
    }
}

/// Shorthand for results of this crate.
pub type Result<T, E = CloudflareError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_names_the_permission_in_cloudflares_words() {
        let e = CloudflareError::Forbidden {
            permission: Some(Permission::DnsEdit),
            message: "Authentication error".into(),
        };
        let s = e.to_string();
        assert!(s.contains("Zone · DNS · Edit"), "{s}");
        assert!(s.contains("DNS records"), "{s}");
        assert!(e.stops_everything());
        assert!(!e.is_transient());
    }

    #[test]
    fn rate_limit_says_when() {
        let e = CloudflareError::RateLimited {
            retry_after: Some(Duration::from_secs(30)),
        };
        assert!(e.to_string().contains("30 seconds"));
        assert_eq!(e.retry_after(), Some(Duration::from_secs(30)));
        assert!(e.is_transient());
    }
}
