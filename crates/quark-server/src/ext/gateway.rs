//! The gateway module slot: the service gateway in front of services and control pages, its private and public listeners, and single sign-on. See [`crate::exposure`].

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The gateway module for this configuration. Always present.
pub fn module(config: &Config) -> Option<Arc<dyn Module>> {
    Some(Arc::new(crate::exposure::GatewayModule::new(config)))
}
