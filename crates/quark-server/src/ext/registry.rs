//! The registry module slot. The in-house OCI registry: its routes under /v2/, image listings, retention and garbage collection. Registers an image resolver for `<user>/<name>` shorthand.
//!
//! Not built yet: this build has no registry module, so the slot offers nothing.

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The registry module for this configuration, or `None` when there is none.
pub fn module(_config: &Config) -> Option<Arc<dyn Module>> {
    None
}
