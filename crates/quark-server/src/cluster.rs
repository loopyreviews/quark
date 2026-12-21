//! The cluster: the `quark-kube` adapter the configuration names, behind one handle.
//!
//! Everything the server asks of Kubernetes goes through [`ClusterHandle`], the `Cluster` trait of
//! `quark-kube`. `QUARK_CLUSTER=fake` gives the fake in its simulated mode, whose pods start, log
//! and finish by themselves, so the dashboard, the CLI and end-to-end tests run without a cluster.

use std::sync::Arc;

pub use quark_kube::{
    Cluster, ClusterConfig, ClusterError, ClusterEvent, ContainerState, FakeCluster, KubeCluster,
    LogOptions, NodeObservation, PodObservation, PodPlan, RestartPolicy,
};

use crate::config::{ClusterMode, Config};

/// The cluster as the application state holds it.
pub type ClusterHandle = Arc<dyn Cluster>;

/// The adapter settings that come from the server's configuration.
pub fn cluster_config(config: &Config) -> ClusterConfig {
    ClusterConfig {
        gpu_resource: config.gpu_resource.clone(),
        native_runtime_class: config.native_runtime_class.clone(),
        ..ClusterConfig::default()
    }
}

/// Connects to the cluster the configuration names.
pub async fn connect(config: &Config) -> Result<ClusterHandle, ClusterError> {
    let settings = cluster_config(config);
    Ok(match &config.cluster {
        ClusterMode::Fake => {
            let fake = FakeCluster::simulated().with_config(settings);
            // As on a real cluster: the namespace Quark is installed in exists before Quark
            // does, and whoever installed it made it.
            fake.add_namespace(&config.namespace);
            Arc::new(fake)
        }
        ClusterMode::InCluster => Arc::new(KubeCluster::in_cluster(settings)?),
        ClusterMode::Kubeconfig { path, context } => {
            Arc::new(KubeCluster::from_kubeconfig(path, context, settings).await?)
        }
    })
}

/// Whether a cluster error is worth retrying later rather than a verdict on the request.
pub fn is_transient(e: &ClusterError) -> bool {
    matches!(e, ClusterError::Unavailable(_) | ClusterError::Conflict(_))
}

/// A short description of the cluster the configuration names, for the startup log.
pub fn describe(config: &Config) -> String {
    match &config.cluster {
        ClusterMode::Fake => "fake (simulated)".into(),
        ClusterMode::InCluster => "in-cluster".into(),
        ClusterMode::Kubeconfig { path, context } => {
            format!("kubeconfig {} (context {context})", path.display())
        }
    }
}
