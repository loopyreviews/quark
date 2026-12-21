//! Optional modules: the registry, the gateway, metrics, dashboards, controls and integrations.
//!
//! Each module lives in its own file here and is listed once in [`all`]. A module brings its own
//! API routes ([`Module::api`], mounted under `/api/v1`), routes outside the API
//! ([`Module::root`], such as `/v2/` for the registry), background tasks ([`Module::start`]),
//! registrations on the seams ([`Module::register`]) and its own state (in [`Extensions`], keyed
//! by its own types). Nothing else in the server needs to change to add one, so two modules
//! written side by side never edit the same lines.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use axum::Router;
use tokio::task::JoinHandle;

use crate::config::Config;
use crate::seams::Seams;
use crate::state::AppState;

pub mod controls;
pub mod dashboards;
pub mod gateway;
pub mod integrations;
pub mod metrics;
pub mod registry;

/// One optional part of the server.
pub trait Module: Send + Sync {
    /// The module's slot, also its name in logs: `registry`, `gateway`, `metrics`, `dashboards`, `controls` or
    /// `integrations`. `/info` reports metrics and Grafana only while `metrics` is mounted.
    fn name(&self) -> &'static str;

    /// Registers on the seams and sets up the module's own state. Runs once, while the server's
    /// state is built and before any request.
    fn register(&self, _seams: &Seams, _extensions: &Extensions) {}

    /// Routes under `/api/v1`. They are merged with the core's, so paths must not clash.
    fn api(&self) -> Router<AppState> {
        Router::new()
    }

    /// Routes outside `/api/v1`, merged at the root.
    fn root(&self) -> Router<AppState> {
        Router::new()
    }

    /// Takes what the module needs before the server starts serving, like its own ports. A
    /// failure stops the server from starting; its message names the setting to fix. Runs once,
    /// after the state is built and before [`Module::start`].
    fn prepare(&self, _state: &AppState) -> anyhow::Result<()> {
        Ok(())
    }

    /// Starts background tasks. Each must end when the server shuts down
    /// ([`AppState::shutdown_signal`]).
    fn start(&self, _state: &AppState) -> Vec<JoinHandle<()>> {
        Vec::new()
    }
}

/// Every module this build has, in a fixed order. Each line is one module's; a slot that has
/// nothing to offer for this configuration returns `None`.
pub fn all(config: &Config) -> Vec<Arc<dyn Module>> {
    [
        registry::module(config),
        gateway::module(config),
        metrics::module(config),
        dashboards::module(config),
        controls::module(config),
        integrations::module(config),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Paths that belong to a slot, with what the slot offers in words that finish "This server does
/// not offer ...". A request for one of these while its slot is empty asked for something this
/// server leaves out, which is a different answer from a path nothing would ever serve.
const SLOT_PATHS: &[(&str, &str, &str)] = &[
    ("/api/v1/images", "registry", "the image registry"),
    ("/api/v1/registry", "registry", "the image registry"),
    ("/v2", "registry", "the image registry"),
    ("/api/v1/metrics", "metrics", "metrics"),
    ("/api/v1/dashboards", "dashboards", "dashboards"),
    ("/api/v1/integrations", "integrations", "integrations"),
    ("/api/v1/controls", "controls", "control pages"),
    ("/gateway", "gateway", "the gateway"),
    ("/metrics", "metrics", "metrics"),
    ("/internal", "metrics", "metrics"),
    ("/grafana", "metrics", "Grafana"),
];

/// The slot whose module serves `path`, and what that slot offers: `("registry", "the image
/// registry")` for `/v2/ada/train/manifests/1`. `None` for a path no slot owns.
pub fn slot_of(path: &str) -> Option<(&'static str, &'static str)> {
    SLOT_PATHS
        .iter()
        .find(|(prefix, _, _)| {
            path.strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        .map(|&(_, slot, offers)| (slot, offers))
}

/// State modules keep for themselves, one value per type. Insert during
/// [`Module::register`]; read anywhere with `state.extensions.get::<T>()`.
#[derive(Default)]
pub struct Extensions {
    map: RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl Extensions {
    /// Stores `value`, replacing an earlier value of the same type.
    pub fn insert<T: Any + Send + Sync>(&self, value: T) {
        self.map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(TypeId::of::<T>(), Arc::new(value));
    }

    /// The value of type `T`, if a module stored one.
    pub fn get<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let value = self
            .map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&TypeId::of::<T>())
            .cloned()?;
        value.downcast::<T>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_belongs_to_the_slot_that_serves_it() {
        let slot = |p| slot_of(p).map(|(slot, _)| slot);
        assert_eq!(slot("/v2"), Some("registry"));
        assert_eq!(slot("/v2/ada/train/manifests/1"), Some("registry"));
        assert_eq!(slot("/api/v1/images/ada/train/tags"), Some("registry"));
        assert_eq!(slot("/api/v1/metrics/query"), Some("metrics"));
        assert_eq!(slot("/internal/prometheus/sd"), Some("metrics"));
        assert_eq!(slot("/grafana/d/1"), Some("metrics"));
        assert_eq!(slot("/api/v1/controls/c-1"), Some("controls"));
        // The core's own paths, and names that only start like a slot's.
        for p in [
            "/",
            "/api/v1/jobs",
            "/api/v1/imagesx",
            "/v2x",
            "/metricsboard",
        ] {
            assert_eq!(slot(p), None, "{p}");
        }
    }

    #[derive(Debug, PartialEq)]
    struct Counter(u32);

    #[test]
    fn extensions_are_keyed_by_type() {
        let e = Extensions::default();
        assert!(e.get::<Counter>().is_none());
        e.insert(Counter(1));
        e.insert(Counter(2));
        assert_eq!(*e.get::<Counter>().unwrap(), Counter(2));
        assert!(e.get::<String>().is_none());
    }
}
