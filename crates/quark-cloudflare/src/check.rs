//! Checking that a token can do what Quark needs, and saying plainly what is missing.
//!
//! Cloudflare's verify endpoints say whether a token is active, not what it may do, so the
//! check makes the read-only calls Quark depends on and notes each one that is refused. Edit
//! rights cannot be proven without making a change, except Cloudflare Tunnel · Edit once a
//! tunnel exists (reading its connector token needs it); the report lists what it could not
//! confirm.

use crate::client::Client;
use crate::error::{CloudflareError, Permission, Result};
use crate::types::{TokenInfo, Tunnel, Zone};

/// Every permission a token needs for Quark to publish through a tunnel.
pub const REQUIRED_PERMISSIONS: [Permission; 3] = [
    Permission::TunnelEdit,
    Permission::DnsEdit,
    Permission::ZoneRead,
];

/// One thing in the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessProblem {
    /// What the problem is about, named as the setup's field: `api_token`, `account_id`,
    /// `zone` or `tunnel`.
    pub field: &'static str,
    /// The permission to add, when that is the fix.
    pub permission: Option<Permission>,
    /// A sentence for the person who made the token.
    pub message: String,
}

/// What [`check_access`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessCheck {
    pub token: Option<TokenInfo>,
    pub zone: Option<Zone>,
    pub tunnel: Option<Tunnel>,
    pub problems: Vec<AccessProblem>,
    /// Permissions that look right as far as reading goes but that only the first change will
    /// prove.
    pub unconfirmed: Vec<Permission>,
}

impl AccessCheck {
    /// Nothing is known to be missing.
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }

    /// One paragraph for people: what is missing, or that everything checked out.
    pub fn summary(&self) -> String {
        if self.problems.is_empty() {
            let mut s = String::from(
                "The token works: Quark found the zone and can read its DNS records and the account's tunnels.",
            );
            if !self.unconfirmed.is_empty() {
                let names: Vec<&str> = self
                    .unconfirmed
                    .iter()
                    .map(|p| p.dashboard_name())
                    .collect();
                s.push_str(&format!(
                    " Cloudflare does not say in advance whether a token may make changes, so {} will be confirmed by the first change.",
                    names.join(" and ")
                ));
            }
            return s;
        }
        let mut s = String::new();
        for (i, p) in self.problems.iter().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            s.push_str(&p.message);
        }
        let missing: Vec<&str> = self
            .problems
            .iter()
            .filter_map(|p| p.permission.map(|p| p.dashboard_name()))
            .collect();
        if !missing.is_empty() {
            s.push_str(&format!(
                " The token needs: {}.",
                REQUIRED_PERMISSIONS
                    .iter()
                    .map(|p| p.dashboard_name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        s
    }
}

fn missing(permission: Permission, scope: &str) -> AccessProblem {
    AccessProblem {
        field: "api_token",
        permission: Some(permission),
        message: format!(
            "The token is missing {} for {scope}, which Quark needs {}.",
            permission.dashboard_name(),
            permission.purpose()
        ),
    }
}

/// Checks a token against an account, a zone and, when it exists already, the tunnel.
///
/// Only failures that say nothing about the token (Cloudflare unreachable, rate limited) come
/// back as an error; everything about the token, the account and the zone is in the report.
pub async fn check_access(
    client: &Client,
    account_id: &str,
    zone_name: &str,
    tunnel_id: Option<&str>,
) -> Result<AccessCheck> {
    let mut check = AccessCheck::default();
    match client.verify_token(account_id).await {
        Ok(info) => check.token = Some(info),
        Err(CloudflareError::Unauthorized { message }) => {
            check.problems.push(AccessProblem {
                field: "api_token",
                permission: None,
                message: format!(
                    "Cloudflare does not accept the token ({message}). Create a new API token and enter it again."
                ),
            });
            return Ok(check);
        }
        Err(e) => return Err(e),
    }

    let account_scope = format!("the account {account_id}");
    match client.list_tunnels(account_id, Some("quark-access-check")).await {
        Ok(_) => {}
        Err(CloudflareError::Forbidden { .. }) => {
            check.problems.push(missing(Permission::TunnelEdit, &account_scope))
        }
        Err(CloudflareError::NotFound { .. }) => check.problems.push(AccessProblem {
            field: "account_id",
            permission: None,
            message: format!(
                "Cloudflare has no account {account_id} that this token can see. Check the account id: it is on the right of the account's overview page."
            ),
        }),
        Err(e) if e.is_transient() => return Err(e),
        Err(e) => check.problems.push(AccessProblem {
            field: "account_id",
            permission: None,
            message: e.to_string(),
        }),
    }

    let zone_scope = format!("the zone {zone_name}");
    match client.find_zone(account_id, zone_name).await {
        Ok(zone) => check.zone = Some(zone),
        Err(CloudflareError::Forbidden { .. }) => {
            check.problems.push(missing(Permission::ZoneRead, &zone_scope))
        }
        Err(CloudflareError::NotFound { .. }) => check.problems.push(AccessProblem {
            field: "zone",
            permission: Some(Permission::ZoneRead),
            message: format!(
                "Quark could not find the zone {zone_name} in the account {account_id}. Check the zone's name, that it is in this account, and that the token's zone resources include it."
            ),
        }),
        Err(e) if e.is_transient() => return Err(e),
        Err(e) => check.problems.push(AccessProblem {
            field: "zone",
            permission: None,
            message: e.to_string(),
        }),
    }

    if let Some(zone) = &check.zone {
        let probe = format!("_quark-access-check.{}", zone.name);
        match client.dns_records_named(&zone.id, &probe).await {
            Ok(_) => check.unconfirmed.push(Permission::DnsEdit),
            Err(CloudflareError::Forbidden { .. }) => check
                .problems
                .push(missing(Permission::DnsEdit, &zone_scope)),
            Err(e) if e.is_transient() => return Err(e),
            Err(e) => check.problems.push(AccessProblem {
                field: "zone",
                permission: None,
                message: e.to_string(),
            }),
        }
    }

    match tunnel_id {
        Some(id) => {
            match client.get_tunnel(account_id, id).await {
                Ok(t) => check.tunnel = Some(t),
                Err(CloudflareError::NotFound { .. }) => check.problems.push(AccessProblem {
                    field: "tunnel",
                    permission: None,
                    message: format!(
                        "The tunnel {id} no longer exists in Cloudflare. Check the integration again to create a new one."
                    ),
                }),
                Err(CloudflareError::Forbidden { .. }) => {}
                Err(e) if e.is_transient() => return Err(e),
                Err(e) => check.problems.push(AccessProblem {
                    field: "tunnel",
                    permission: None,
                    message: e.to_string(),
                }),
            }
            if check.tunnel.is_some() {
                match client.tunnel_token(account_id, id).await {
                    Ok(_) => {}
                    Err(CloudflareError::Forbidden { .. }) => check
                        .problems
                        .push(missing(Permission::TunnelEdit, &account_scope)),
                    Err(e) if e.is_transient() => return Err(e),
                    Err(e) => check.problems.push(AccessProblem {
                        field: "tunnel",
                        permission: None,
                        message: e.to_string(),
                    }),
                }
            }
        }
        None => {
            if !check
                .problems
                .iter()
                .any(|p| p.permission == Some(Permission::TunnelEdit))
            {
                check.unconfirmed.insert(0, Permission::TunnelEdit);
            }
        }
    }
    Ok(check)
}
