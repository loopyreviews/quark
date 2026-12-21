//! The integrations module slot: the domains services are published under, the Cloudflare reconciler and the tunnel connectors. See [`crate::exposure`].

use std::sync::Arc;

use super::Module;
use crate::config::Config;

/// The integrations module for this configuration. Always present.
pub fn module(config: &Config) -> Option<Arc<dyn Module>> {
    Some(Arc::new(crate::exposure::IntegrationsModule::new(config)))
}
