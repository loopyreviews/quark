//! The dashboards module slot. Dashboards, and the `dashboards` part of a manifest through `crate::seams::ManifestPart`.
use super::Module;
use crate::{Config, observability::Dashboards};
use std::sync::Arc;

/// Mount the dashboards routes for this configuration.
pub fn module(config: &Config) -> Option<Arc<dyn Module>> {
    (config.metrics.prometheus_url.is_some() || config.metrics.grafana_url.is_some())
        .then(|| Arc::new(Dashboards) as Arc<dyn Module>)
}
