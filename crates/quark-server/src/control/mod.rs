//! The controllers: tasks that make the cluster match the store.
//!
//! | Controller | Pass |
//! |---|---|
//! | [`nodes`] | Mirrors the cluster's nodes into the store and reads live usage. |
//! | [`scheduler`] | Plans the queue with `quark-sched`, admits jobs and creates their pods. |
//! | [`jobs`] | Moves jobs through their lives from what their pods do. |
//! | [`services`] | Keeps each service's replicas, rollouts, expiry and suspension. |
//! | [`ledger`] | Records when pods ran, and settles finished jobs. |
//!
//! Each runs one pass at a time, when nudged (by a handler through [`Wake`], or by a cluster event),
//! and on a slow timer in case a nudge was missed. A pass reads everything it needs from the store
//! and the cluster and keeps nothing between passes but caches, so it is correct if the server
//! stops between any two lines, and it fails harmlessly, to be tried again, while the cluster API
//! is down. Every write is a guarded transition in the store; every cluster call can be repeated.

use std::sync::Mutex;
use std::time::Duration;

use futures::StreamExt as _;
use quark_kube::{ClusterEvent, Metrics};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::state::AppState;

pub mod jobs;
pub mod ledger;
pub mod nodes;
pub mod pods;
pub mod scheduler;
pub mod services;

/// How often each controller runs without a nudge.
const SCHEDULER_EVERY: Duration = Duration::from_secs(10);
const JOBS_EVERY: Duration = Duration::from_secs(10);
const SERVICES_EVERY: Duration = Duration::from_secs(10);
const NODES_EVERY: Duration = Duration::from_secs(30);
const LEDGER_EVERY: Duration = Duration::from_secs(15);
/// How long to wait before watching the cluster again after the watch ended.
const REWATCH_AFTER: Duration = Duration::from_secs(2);

/// One nudge per controller. A nudge while a pass runs makes exactly one more pass afterwards,
/// however many nudges arrive.
#[derive(Debug, Default)]
pub struct Wake {
    pub scheduler: Notify,
    pub jobs: Notify,
    pub services: Notify,
    pub nodes: Notify,
    pub ledger: Notify,
}

impl Wake {
    /// Something about jobs changed: a submission, a cancellation, a priority.
    pub fn jobs(&self) {
        self.scheduler.notify_one();
        self.jobs.notify_one();
    }

    /// Something about services changed.
    pub fn services(&self) {
        self.services.notify_one();
    }

    /// Room may have changed: wake everything that places work.
    pub fn room(&self) {
        self.scheduler.notify_one();
        self.services.notify_one();
        self.ledger.notify_one();
    }

    /// Pods changed in the cluster.
    pub fn pods(&self) {
        self.jobs.notify_one();
        self.services.notify_one();
        self.ledger.notify_one();
    }

    /// Everything.
    pub fn all(&self) {
        self.scheduler.notify_one();
        self.jobs.notify_one();
        self.services.notify_one();
        self.nodes.notify_one();
        self.ledger.notify_one();
    }
}

/// Live usage from the metrics API, as the nodes controller last read it. Shown on nodes; never
/// used for accounting.
#[derive(Debug, Default)]
pub struct Live {
    metrics: Mutex<Option<Metrics>>,
}

impl Live {
    pub fn set(&self, metrics: Option<Metrics>) {
        *self.metrics.lock().unwrap_or_else(|e| e.into_inner()) = metrics;
    }

    pub fn get(&self) -> Option<Metrics> {
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Starts the controllers and the cluster watch. They end when the server shuts down.
pub fn spawn(state: &AppState) -> Vec<JoinHandle<()>> {
    vec![
        tokio::spawn(watch(state.clone())),
        run(
            state,
            "nodes",
            |w| &w.nodes,
            NODES_EVERY,
            |s| Box::pin(async move { nodes::pass(&s).await }),
        ),
        run(
            state,
            "scheduler",
            |w| &w.scheduler,
            SCHEDULER_EVERY,
            |s| Box::pin(async move { scheduler::pass(&s).await }),
        ),
        run(
            state,
            "jobs",
            |w| &w.jobs,
            JOBS_EVERY,
            |s| Box::pin(async move { jobs::pass(&s).await }),
        ),
        run(
            state,
            "services",
            |w| &w.services,
            SERVICES_EVERY,
            |s| Box::pin(async move { services::pass(&s).await }),
        ),
        run(
            state,
            "ledger",
            |w| &w.ledger,
            LEDGER_EVERY,
            |s| Box::pin(async move { ledger::pass(&s).await }),
        ),
    ]
}

type Pass = fn(AppState) -> futures::future::BoxFuture<'static, anyhow::Result<()>>;

fn run(
    state: &AppState,
    name: &'static str,
    nudge: fn(&Wake) -> &Notify,
    every: Duration,
    pass: Pass,
) -> JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        let mut stop = state.shutdown_signal();
        // Log a failing pass once, then again only when it recovers, so a cluster that is down
        // for an hour does not write a line every ten seconds.
        let mut failing = false;
        loop {
            if state.is_shutting_down() {
                break;
            }
            match pass(state.clone()).await {
                Ok(()) => {
                    if failing {
                        tracing::info!(controller = name, "controller recovered");
                    }
                    failing = false;
                }
                Err(e) => {
                    if !failing {
                        tracing::warn!(controller = name, error = %format!("{e:#}"), "controller pass failed; will try again");
                    }
                    failing = true;
                }
            }
            tokio::select! {
                _ = nudge(&state.wake).notified() => {}
                _ = tokio::time::sleep(every) => {}
                _ = AppState::stopping(&mut stop) => break,
            }
        }
    })
}

/// Turns cluster events into nudges. The watch reconnects by itself; if it ends anyway, start
/// another.
async fn watch(state: AppState) {
    let mut stop = state.shutdown_signal();
    loop {
        let mut events = state.cluster.watch();
        loop {
            let event = tokio::select! {
                e = events.next() => e,
                _ = AppState::stopping(&mut stop) => return,
            };
            match event {
                Some(ClusterEvent::PodObserved(_) | ClusterEvent::PodGone(_)) => state.wake.pods(),
                Some(ClusterEvent::NodeObserved(_) | ClusterEvent::NodeGone(_)) => {
                    state.wake.nodes.notify_one();
                    state.wake.pods();
                }
                Some(ClusterEvent::Resynced) => state.wake.all(),
                None => break,
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(REWATCH_AFTER) => {}
            _ = AppState::stopping(&mut stop) => return,
        }
    }
}

/// Runs every pass once, in the order a running server converges in: for tests and for
/// `quark-server` tools that want the state settled now.
pub async fn settle(state: &AppState) -> anyhow::Result<()> {
    nodes::pass(state).await?;
    scheduler::pass(state).await?;
    jobs::pass(state).await?;
    services::pass(state).await?;
    ledger::pass(state).await?;
    Ok(())
}
