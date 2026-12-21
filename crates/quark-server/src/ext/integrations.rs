//! The integrations module slot. Cloudflare integrations. Registers `crate::seams::Integrations` so services can be published.
//!
//! Not built yet: this build has no integrations module, so the slot offers nothing.

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The integrations module for this configuration, or `None` when there is none.
pub fn module(_config: &Config) -> Option<Arc<dyn Module>> {
    None
}
