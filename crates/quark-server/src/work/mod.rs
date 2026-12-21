//! Work: what jobs and services are, as the API and the controllers share it. Submission, views,
//! actions, pod plans, logs and the hostnames services answer on.

pub mod exposure;
pub mod logs;
pub mod ops;
pub mod podplan;
pub mod snapshot;
pub mod submit;
pub mod views;

/// The purpose secrets are sealed under with the master key.
pub const SECRET_PURPOSE: &str = "user secret";
