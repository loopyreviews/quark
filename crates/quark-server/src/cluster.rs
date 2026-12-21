//! The seam between the server and Kubernetes.
//!
//! The `quark-kube` crate (its `Cluster` trait, the real adapter and the fake) is written apart
//! from this one. Until it is wired in, the server depends only on [`ClusterLink`], the little it
//! needs in stage 1: whether the cluster answers, for `/readyz`. Stage 2 replaces
//! [`ClusterHandle`] and [`connect`] here, and nothing else in the server changes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::ClusterMode;

/// Why the cluster could not be used.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ClusterError(pub String);

/// What the server asks of the cluster.
#[async_trait::async_trait]
pub trait ClusterLink: Send + Sync + 'static {
    /// Answers when the cluster's API answers.
    async fn check(&self) -> Result<(), ClusterError>;
    /// A short description for logs, like `fake` or `in-cluster`.
    fn describe(&self) -> String;
}

/// The cluster as the application state holds it.
pub type ClusterHandle = Arc<dyn ClusterLink>;

/// Connects to the cluster the configuration names.
pub async fn connect(mode: &ClusterMode) -> Result<ClusterHandle, ClusterError> {
    match mode {
        ClusterMode::Fake => Ok(Arc::new(FakeCluster::default())),
        ClusterMode::InCluster | ClusterMode::Kubeconfig { .. } => Err(ClusterError(
            "This build of quark-server does not include the Kubernetes adapter yet, so it can \
             only run with QUARK_CLUSTER=fake."
                .into(),
        )),
    }
}

/// An in-memory cluster. Tests can make it stop answering.
#[derive(Debug)]
pub struct FakeCluster {
    up: AtomicBool,
}

impl Default for FakeCluster {
    fn default() -> Self {
        FakeCluster {
            up: AtomicBool::new(true),
        }
    }
}

impl FakeCluster {
    pub fn set_up(&self, up: bool) {
        self.up.store(up, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl ClusterLink for FakeCluster {
    async fn check(&self) -> Result<(), ClusterError> {
        if self.up.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(ClusterError(
                "The fake cluster was told to stop answering.".into(),
            ))
        }
    }

    fn describe(&self) -> String {
        "fake".into()
    }
}
