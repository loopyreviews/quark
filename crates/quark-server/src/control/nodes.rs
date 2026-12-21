//! The nodes controller: mirrors the cluster's nodes into the store, marks nodes that left, and
//! keeps live usage in memory. An admin's settings for a node (pool, reserve, whether Quark places
//! work there) live only in the store and survive the node's reports.

use quark_model::Runtime;
use quark_store::NodeReport;

use crate::state::AppState;

/// One pass.
pub async fn pass(state: &AppState) -> anyhow::Result<()> {
    let observed = state.cluster.nodes().await?;
    // The native runtime is offered where its RuntimeClass exists. A cluster that cannot list
    // runtime classes offers containers only.
    let native = match &state.config.native_runtime_class {
        Some(class) => match state.cluster.runtime_classes().await {
            Ok(classes) => classes.iter().any(|c| c == class),
            Err(e) => {
                tracing::debug!(error = %e, "cannot list runtime classes");
                false
            }
        },
        None => false,
    };
    let now = state.now();
    let mut present = Vec::with_capacity(observed.len());
    for n in observed {
        let mut runtimes = vec![Runtime::Container];
        if native {
            runtimes.push(Runtime::Native);
        }
        let pool = n.labels.get(quark_model::labels::POOL).cloned();
        state
            .store
            .report_node(
                &NodeReport {
                    name: n.name.clone(),
                    ready: n.ready,
                    cordoned: n.cordoned,
                    capacity: n.capacity,
                    allocatable: n.allocatable,
                    other: n.other,
                    runtimes,
                    labels: n.labels,
                    info: n.info,
                    pool,
                },
                now,
            )
            .await?;
        present.push(n.name);
    }
    let gone = state.store.mark_nodes_gone(&present, now).await?;
    for name in &gone {
        tracing::warn!(node = %name, "a node left the cluster");
    }

    match state.cluster.metrics().await {
        Ok(m) => state.live.set(m),
        Err(e) => {
            tracing::debug!(error = %e, "cannot read live usage");
            state.live.set(None);
        }
    }

    state.hub.changed("nodes", None, None);
    if !gone.is_empty() {
        state.wake.pods();
    }
    state.wake.room();
    Ok(())
}
