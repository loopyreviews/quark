//! What each integration's last setup check, reconcile, connector and probe said, and the one
//! place that turns those into the integration's `status` and `message`.
//!
//! Several loops learn things about an integration at different times. Each records its own
//! fact here; [`settle`] then works out the status from all of them and writes it if it
//! changed, so one loop can never overwrite another's finding with a stale verdict.

use std::collections::HashMap;
use std::sync::Mutex;

use quark_cloudflare::ProbeOutcome;
use quark_model::IntegrationStatus;

use crate::state::AppState;

/// How an integration's connector is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConnectorState {
    /// Quark runs no connector for it.
    #[default]
    None,
    /// The pod exists but is not ready yet.
    Starting,
    Running,
    /// The pod cannot be created or keeps failing. The message says why.
    Trouble(String),
}

/// Everything known about one integration.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// A problem with the token, the zone or the tunnel, found by setup or `check`.
    pub setup: Option<String>,
    /// The last reconcile's failure, if it failed.
    pub reconcile: Option<String>,
    /// Warnings of the last reconcile, like a certificate that will not cover the domain.
    pub warnings: Vec<String>,
    /// Hostnames the last reconcile could not publish, each with why: a record someone else
    /// made is in the way, or the name is outside the zone. That is the name's trouble, not the
    /// integration's, which goes on working for every other name.
    pub names: std::collections::BTreeMap<String, String>,
    pub connector: ConnectorState,
    pub probe: Option<ProbeOutcome>,
    /// The live connections Cloudflare reported at the last check.
    pub connections: Option<usize>,
}

impl Facts {
    /// The status and message these facts amount to.
    pub fn verdict(&self) -> (IntegrationStatus, Option<String>) {
        if let Some(m) = &self.setup {
            return (IntegrationStatus::Error, Some(m.clone()));
        }
        if let Some(m) = &self.reconcile {
            return (IntegrationStatus::Error, Some(m.clone()));
        }
        if let ConnectorState::Trouble(m) = &self.connector {
            return (IntegrationStatus::Error, Some(m.clone()));
        }
        // Before the probe: nothing can answer through a tunnel whose connector is not up yet,
        // so what a probe found in the meantime says nothing about the route.
        if self.connector == ConnectorState::Starting {
            return (
                IntegrationStatus::Pending,
                Some("The tunnel's connector is starting.".into()),
            );
        }
        if let Some(ProbeOutcome::Wrong { message, .. }) = &self.probe {
            return (IntegrationStatus::Error, Some(message.clone()));
        }
        let mut notes = self.warnings.clone();
        notes.extend(self.names.values().cloned());
        if let Some(ProbeOutcome::Unknown { message, .. }) = &self.probe {
            notes.push(message.clone());
        }
        if let Some(n) = self.connections {
            notes.push(match n {
                0 => "Cloudflare reports no live connections for the tunnel yet.".to_string(),
                1 => "The tunnel has 1 live connection.".to_string(),
                n => format!("The tunnel has {n} live connections."),
            });
        }
        let message = (!notes.is_empty()).then(|| notes.join(" "));
        (IntegrationStatus::Ready, message)
    }
}

/// Facts by integration id.
#[derive(Default)]
pub struct Health {
    facts: Mutex<HashMap<String, Facts>>,
}

impl Health {
    /// Changes the facts of `id`.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut Facts)) {
        let mut all = self.facts.lock().unwrap_or_else(|e| e.into_inner());
        f(all.entry(id.to_string()).or_default());
    }

    /// The facts of `id`.
    pub fn get(&self, id: &str) -> Facts {
        self.facts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .unwrap_or_default()
    }

    /// Why `hostname` could not be published at the last reconcile of the integration it goes
    /// through, if it could not.
    pub fn name_problem(&self, integration: &str, hostname: &str) -> Option<String> {
        self.facts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(integration)
            .and_then(|f| f.names.get(hostname).cloned())
    }

    /// Forgets `id`.
    pub fn forget(&self, id: &str) {
        self.facts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }
}

/// Writes the status the facts of `id` amount to, if it changed, and announces it. Returns the
/// status now stored.
pub async fn settle(state: &AppState, id: &str) -> anyhow::Result<Option<IntegrationStatus>> {
    let Some(ex) = super::Exposure::of(state) else {
        return Ok(None);
    };
    let Some(row) = state.store.integration(id).await? else {
        return Ok(None);
    };
    let (status, message) = ex.health.get(id).verdict();
    if row.status != status || row.message != message {
        state
            .store
            .set_integration_status(id, status, message.as_deref(), state.now())
            .await?;
        if status != row.status {
            tracing::info!(integration = %id, status = ?status, message = message.as_deref().unwrap_or(""), "an integration's status changed");
        }
        super::announce(state, super::INTEGRATIONS_TOPIC, None);
        // The route table and Quark's own address depend on which integrations are ready.
        if let Err(e) = super::table::refresh(state).await {
            tracing::warn!(error = %e, "cannot rebuild the gateway's routes");
        }
    }
    Ok(Some(status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worst_fact_wins_and_unknown_probes_only_inform() {
        let mut f = Facts::default();
        assert_eq!(f.verdict(), (IntegrationStatus::Ready, None));
        f.connector = ConnectorState::Starting;
        assert_eq!(f.verdict().0, IntegrationStatus::Pending);
        f.connector = ConnectorState::Running;
        f.probe = Some(ProbeOutcome::Unknown {
            hostname: "x.example.com".into(),
            message: "Asking x.example.com did not answer in time.".into(),
        });
        let (s, m) = f.verdict();
        assert_eq!(s, IntegrationStatus::Ready);
        assert!(m.unwrap().contains("did not answer"));
        f.probe = Some(ProbeOutcome::Wrong {
            hostname: "x.example.com".into(),
            message: "Something else answered.".into(),
        });
        assert_eq!(f.verdict().0, IntegrationStatus::Error);
        // While the connector is still starting, a probe that met an unready edge is no verdict.
        f.connector = ConnectorState::Starting;
        assert_eq!(f.verdict().0, IntegrationStatus::Pending);
        f.connector = ConnectorState::Running;
        f.setup = Some("The token was refused.".into());
        assert_eq!(f.verdict().1.as_deref(), Some("The token was refused."));
    }

    #[test]
    fn a_name_that_cannot_be_published_is_a_note_not_an_error() {
        let mut f = Facts::default();
        f.names.insert(
            "example.com".into(),
            "example.com already has a DNS record (A) that Quark did not create.".into(),
        );
        let (status, message) = f.verdict();
        assert_eq!(status, IntegrationStatus::Ready);
        assert!(message.unwrap().contains("already has a DNS record"));
    }
}
