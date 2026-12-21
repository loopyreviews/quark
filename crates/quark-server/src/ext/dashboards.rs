//! The dashboards module slot. Dashboards, and the `dashboards` part of a manifest through `crate::seams::ManifestPart`.
//!
//! Not built yet: this build has no dashboards module, so the slot offers nothing.

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The dashboards module for this configuration, or `None` when there is none.
pub fn module(_config: &Config) -> Option<Arc<dyn Module>> {
    None
}
