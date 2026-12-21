//! The metrics module slot. Prometheus and Grafana: scrape targets from `crate::seams::running_pods`, pushed metrics checked with `crate::seams::verify_metrics_token`, and query confinement.
use super::Module;
use crate::{Config, observability::Monitoring};
use std::sync::Arc;

/// Mount the metrics routes for this configuration.
pub fn module(config: &Config) -> Option<Arc<dyn Module>> {
    Some(Arc::new(Monitoring::new(config)))
}
