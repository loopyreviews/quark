//! The gateway module slot. The service gateway: routing by hostname to the upstreams in `crate::seams`, access checks and expiry pages.
//!
//! Not built yet: this build has no gateway module, so the slot offers nothing.

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The gateway module for this configuration, or `None` when there is none.
pub fn module(_config: &Config) -> Option<Arc<dyn Module>> {
    None
}
