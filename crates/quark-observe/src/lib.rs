//! Scraping, instrumentation, tenant-scoped queries and embedded dashboards.
#![deny(missing_docs)]

mod scrape;
pub use scrape::*;
mod metrics;
pub use metrics::*;
mod push;
pub use push::*;
mod query;
pub use query::*;
mod client;
pub use client::*;
mod dashboard;
pub use dashboard::*;
mod grafana;
pub use grafana::*;
