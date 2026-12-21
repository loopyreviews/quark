//! The in-house registry lives on the main listener.
use super::Module;
use crate::config::Config;
use std::sync::Arc;

/// The registry is available on every installation with a data directory.
pub fn module(_: &Config) -> Option<Arc<dyn Module>> {
    Some(Arc::new(crate::images::Images))
}
