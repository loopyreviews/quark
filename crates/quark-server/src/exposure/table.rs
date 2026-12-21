//! The gateway's route table: every hostname Quark answers on, in memory.
//!
//! The gateway resolves a hostname on every request, so it never asks the database: it reads
//! this table. The table is rebuilt from the store when the hub announces a change to routes,
//! services, controls or integrations (a burst of changes is one rebuild), and every thirty
//! seconds in case an announcement was missed. A service's state and replicas, a control's
//! actions and the access rules all come along, so a change takes effect without a restart.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use quark_gateway::{LookupError, Route, RouteTarget, Routes, UpstreamAddr};
use quark_model::IntegrationScope;

use super::Exposure;
use crate::state::AppState;
use crate::work::exposure::SERVICE;

/// The route kind of a control.
pub const CONTROL: &str = "control";

/// The topics whose changes rebuild the table.
const TOPICS: [&str; 4] = [
    crate::seams::ROUTES_TOPIC,
    "services",
    super::CONTROLS_TOPIC,
    super::INTEGRATIONS_TOPIC,
];

/// How long to wait for a burst of changes to settle before rebuilding.
const SETTLE: Duration = Duration::from_millis(100);
/// How often the table is rebuilt even when nothing was announced.
const EVERY: Duration = Duration::from_secs(30);

/// Hostname to route.
#[derive(Default)]
pub struct RouteTable {
    map: RwLock<Arc<HashMap<String, Route>>>,
}

impl RouteTable {
    /// The route of `host` (lowercase, without a port), if any.
    pub fn get(&self, host: &str) -> Option<Route> {
        self.map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(host)
            .cloned()
    }

    /// How many hostnames the table holds.
    pub fn len(&self) -> usize {
        self.map.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Whether the table is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn replace(&self, map: HashMap<String, Route>) {
        *self.map.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(map);
    }
}

#[async_trait]
impl Routes for RouteTable {
    async fn resolve(&self, host: &str) -> Result<Option<Route>, LookupError> {
        Ok(self.get(host))
    }
}

/// Splits `host:port` as seam (c) gives it.
fn split_address(address: &str) -> Option<UpstreamAddr> {
    let (host, port) = address.rsplit_once(':')?;
    Some(UpstreamAddr {
        host: host.to_string(),
        port: port.parse().ok()?,
    })
}

/// Rebuilds the table from the store now. Also decides whether Quark's own address is answered
/// on the public gateway.
pub async fn refresh(state: &AppState) -> anyhow::Result<()> {
    let Some(ex) = Exposure::of(state) else {
        return Ok(());
    };
    let overrides = ex.upstream_override();
    // Routes made by any path get their port here at the latest, and the gateway's map of
    // ports follows the routes.
    super::ports::assign(state).await?;
    let rows = state.store.routes().await?;
    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        let route = match r.kind.as_str() {
            SERVICE => {
                let Some(svc) = state.store.service_by_id(&r.target_id).await? else {
                    continue;
                };
                if svc.deleted_at.is_some() {
                    continue;
                }
                let upstream = match overrides.as_ref().and_then(|f| f(&svc.id)) {
                    Some(u) => u,
                    None => {
                        let address = crate::work::views::internal_address(&svc);
                        match split_address(&address) {
                            Some(u) => u,
                            None => {
                                tracing::warn!(service = %svc.id, %address, "a service's address cannot be routed to");
                                continue;
                            }
                        }
                    }
                };
                Route {
                    id: svc.id.clone(),
                    name: svc.spec.name.clone(),
                    owner: svc.owner.clone(),
                    published: r.public,
                    access: svc.spec.expose.access.clone(),
                    expires_at: svc.expires_at,
                    target: RouteTarget::Service {
                        upstream,
                        state: svc.state,
                    },
                }
            }
            CONTROL => {
                let Some(c) = state.store.control(&r.target_id).await? else {
                    continue;
                };
                Route {
                    id: c.id.clone(),
                    name: c.spec.name.clone(),
                    owner: c.owner.clone(),
                    published: r.public,
                    access: c.spec.expose.access.clone(),
                    expires_at: c.expires_at,
                    target: RouteTarget::Control {
                        title: c.spec.title.clone(),
                        actions: c.spec.actions.clone(),
                    },
                }
            }
            _ => continue,
        };
        map.insert(r.hostname.to_ascii_lowercase(), route);
    }
    ex.table.replace(map);

    // Quark's own addresses go through the public gateway while one of them falls under the
    // domain of a platform integration, whatever that integration's status: traffic for the
    // dashboard may well be arriving while its connector restarts or its last check found
    // something, and answering it then is the point. An alias under no such domain is answered
    // along with them: whoever runs the platform sends it here by hand, through the same
    // connector.
    let covered = state.store.integrations().await?.into_iter().any(|i| {
        i.scope == IntegrationScope::Platform
            && ex
                .own_site
                .hosts()
                .iter()
                .any(|host| super::integrations::under(host, &i.config.domain))
    });
    ex.own_site.set_active(covered);
    Ok(())
}

/// Keeps the table current until the server stops.
pub async fn run(state: AppState) {
    let mut changes = state.hub.subscribe();
    let mut stop = state.shutdown_signal();
    let mut tick = tokio::time::interval(EVERY);
    loop {
        if let Err(e) = refresh(&state).await {
            tracing::warn!(error = %e, "cannot rebuild the gateway's routes; keeping the last ones");
        }
        tokio::select! {
            _ = AppState::stopping(&mut stop) => return,
            _ = tick.tick() => {}
            got = changes.recv() => {
                match got {
                    Ok(c) if !TOPICS.contains(&c.topic.as_str()) => continue,
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
                // Let a burst settle, then take everything it announced at once.
                tokio::time::sleep(SETTLE).await;
                while changes.try_recv().is_ok() {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_split_at_the_last_colon() {
        assert_eq!(
            split_address("s-4kz7n2qf8m.quark-ada.svc.cluster.local:8080"),
            Some(UpstreamAddr {
                host: "s-4kz7n2qf8m.quark-ada.svc.cluster.local".into(),
                port: 8080
            })
        );
        assert_eq!(split_address("nohost"), None);
        assert_eq!(split_address("host:notaport"), None);
    }
}
