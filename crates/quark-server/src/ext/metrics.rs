//! The metrics module slot. Prometheus and Grafana: scrape targets from `crate::seams::running_pods`, pushed metrics checked with `crate::seams::verify_metrics_token`, and query confinement.
//!
//! Not built yet: this build has no metrics module, so the slot offers nothing.

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The metrics module for this configuration, or `None` when there is none.
pub fn module(_config: &Config) -> Option<Arc<dyn Module>> {
    None
}
