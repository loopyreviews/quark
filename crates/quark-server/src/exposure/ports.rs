//! Port mode (`QUARK_GATEWAY_PORTS`): for installations without wildcard DNS, each private route
//! also holds one port of a range, and the private gateway listens on every port of it. A route's
//! port is stored, so it keeps its address across restarts, and it is freed when the route goes.
//!
//! The gateway reads which route holds a port from memory ([`PortMap`]); the store is asked only
//! when routes change, never per request.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use quark_gateway::PortRoutes;

use crate::config::{Config, PortRange};
use crate::state::AppState;

/// Which route holds which port, for the gateway's hot path.
pub struct PortMap {
    host: String,
    by_port: RwLock<Arc<HashMap<u16, String>>>,
}

impl PortMap {
    /// An empty map for the dashboard's host.
    pub fn new(config: &Config) -> PortMap {
        PortMap {
            host: config.base_url.host_str().unwrap_or_default().to_string(),
            by_port: RwLock::new(Arc::default()),
        }
    }

    fn set(&self, ports: Vec<(u16, String)>) {
        *self.by_port.write().unwrap_or_else(|e| e.into_inner()) =
            Arc::new(ports.into_iter().collect());
    }

    fn current(&self) -> Arc<HashMap<u16, String>> {
        self.by_port
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl PortRoutes for PortMap {
    fn host(&self) -> &str {
        &self.host
    }

    fn hostname(&self, port: u16) -> Option<String> {
        self.current().get(&port).cloned()
    }

    fn port(&self, hostname: &str) -> Option<u16> {
        self.current()
            .iter()
            .find(|(_, h)| h.as_str() == hostname)
            .map(|(p, _)| *p)
    }
}

/// The range, when port mode is on.
pub fn range(state: &AppState) -> Option<PortRange> {
    state.config.gateway.ports
}

/// Gives every private route without a port one, frees ports outside the range, and refreshes
/// the gateway's map. Returns the hostnames left without a port because the range is full.
/// Nothing to do, and nothing returned, when port mode is off.
pub async fn assign(state: &AppState) -> anyhow::Result<Vec<String>> {
    let Some(range) = range(state) else {
        return Ok(Vec::new());
    };
    let left = state
        .store
        .assign_gateway_ports(range.first, range.last, state.now())
        .await?;
    let held = state.store.gateway_ports().await?;
    if let Some(ex) = super::Exposure::of(state) {
        ex.ports.set(held);
    }
    Ok(left)
}

/// The ports the routes of `hostnames` hold, giving ports to any that have none yet.
pub async fn ports_of(
    state: &AppState,
    hostnames: &[String],
) -> anyhow::Result<HashMap<String, u16>> {
    if range(state).is_none() || hostnames.is_empty() {
        return Ok(HashMap::new());
    }
    assign(state).await?;
    Ok(state
        .store
        .gateway_ports()
        .await?
        .into_iter()
        .filter(|(_, h)| hostnames.contains(h))
        .map(|(p, h)| (h, p))
        .collect())
}

/// Project the allocator without changing routes, the cursor or any held port. Services
/// are inserted together, then controls one at a time, assigning after each control.
pub async fn preview(
    state: &AppState,
    owner: &quark_store::UserRow,
    manifest: &quark_model::Manifest,
    mut removed: std::collections::BTreeSet<String>,
    replace: bool,
) -> anyhow::Result<HashMap<String, u16>> {
    let Some(range) =
        range(state).filter(|_| !manifest.services.is_empty() || !manifest.controls.is_empty())
    else {
        return Ok(HashMap::new());
    };
    if let Some(p) = manifest.pipeline.as_deref().filter(|_| replace) {
        removed.extend(
            state
                .store
                .pipeline_controls(&owner.id, p)
                .await?
                .into_iter()
                .map(|c| c.id),
        );
    }
    let routes = state.store.routes().await?;
    let kept: std::collections::HashSet<_> = routes
        .iter()
        .filter(|r| !r.public && !removed.contains(&r.target_id))
        .map(|r| &r.hostname)
        .collect();
    let held: std::collections::HashSet<_> = state
        .store
        .gateway_ports()
        .await?
        .into_iter()
        .filter(|(p, h)| (range.first..=range.last).contains(p) && kept.contains(h))
        .map(|(p, _)| p)
        .collect();
    let waiting = kept.len().saturating_sub(held.len());
    let free = state
        .store
        .gateway_port_order(range.first, range.last)
        .await?
        .into_iter()
        .filter(|p| !held.contains(p))
        .skip(waiting);
    let host = |name: &str| {
        crate::work::exposure::private_hostname(
            state,
            &quark_model::ids::service_host_label(name, &owner.username),
        )
    };
    let mut hosts: Vec<_> = manifest
        .services
        .iter()
        .filter_map(|s| host(&s.name))
        .collect();
    let mut controls = manifest.controls.iter().filter_map(|c| host(&c.name));
    hosts.extend(controls.next());
    hosts.sort();
    Ok(hosts.into_iter().chain(controls).zip(free).collect())
}

/// The address of a route through its port: the dashboard's host, over plain HTTP.
pub fn url(state: &AppState, port: u16) -> String {
    let host = state.config.base_url.host_str().unwrap_or("localhost");
    format!("http://{host}:{port}")
}

/// Why a route of the range has no port, for a service's `message`.
pub fn no_port_message(range: PortRange) -> String {
    format!(
        "Every port of QUARK_GATEWAY_PORTS ({range}) is taken, so this has no private address \
         yet. It gets one as soon as another service or control is deleted."
    )
}
