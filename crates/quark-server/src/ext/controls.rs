//! The controls module slot: control pages, their routes, their part of a manifest and their expiry. See [`crate::exposure`].

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The controls module for this configuration. Always present.
pub fn module(config: &Config) -> Option<Arc<dyn Module>> {
    Some(Arc::new(crate::exposure::ControlsModule::new(config)))
}
