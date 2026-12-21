//! Prometheus collection, workload telemetry and Grafana behind Quark's session.
mod collect;
mod dashboards;
mod grafana;
mod metrics;

use crate::{
    AppState, Config,
    ext::{Extensions, Module},
    seams::Seams,
};
use axum::{
    Router,
    routing::{any, get, post},
};
use quark_gateway::{Forwarder, ForwarderConfig};
use quark_observe::{Grafana, Metrics, Prometheus};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::task::JoinHandle;

pub use collect::append_metrics;
pub(crate) use collect::{api_middleware, observe_pods, scheduler_pass};
pub(crate) use dashboards::Dashboards;

pub(crate) struct Monitoring {
    prometheus: Option<Prometheus>,
    grafana: Option<Grafana>,
}

impl Monitoring {
    pub(crate) fn new(c: &Config) -> Self {
        // The fake cluster never initializes kube-client's TLS provider.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            prometheus: c.metrics.prometheus_url.as_ref().and_then(|u| {
                Prometheus::new(u.as_str())
                    .map_err(|e| tracing::error!(%e,"Cannot configure Prometheus"))
                    .ok()
            }),
            grafana: c.metrics.grafana_url.as_ref().and_then(|u| {
                Grafana::new(u.as_str())
                    .map_err(|e| tracing::error!(%e,"Cannot configure Grafana"))
                    .ok()
            }),
        }
    }
}

struct Runtime {
    prom: Option<Prometheus>,
    prom_ready: AtomicBool,
    grafana_ready: AtomicBool,
    forwarder: Forwarder,
    pushes: Mutex<metrics::Pushed>,
    observations: collect::Observations,
    instruments: Option<Metrics>,
    wake: tokio::sync::Notify,
}

fn runtime(s: &AppState) -> crate::error::ApiResult<Arc<Runtime>> {
    s.extensions.get::<Runtime>().ok_or_else(|| {
        quark_model::ApiError::not_configured("Monitoring is disabled.")
            .hint("Configure QUARK_PROMETHEUS_URL.")
            .into()
    })
}

pub(crate) fn grafana_ready(s: &AppState) -> bool {
    s.extensions
        .get::<Runtime>()
        .is_some_and(|r| r.grafana_ready.load(Ordering::Acquire))
}
pub(crate) fn prometheus_ready(s: &AppState) -> bool {
    s.extensions
        .get::<Runtime>()
        .is_some_and(|r| r.prom_ready.load(Ordering::Acquire))
}

impl Module for Monitoring {
    fn name(&self) -> &'static str {
        "metrics"
    }
    fn register(&self, seams: &Seams, extensions: &Extensions) {
        extensions.insert(Runtime {
            prom: self.prometheus.clone(),
            prom_ready: AtomicBool::new(false),
            grafana_ready: AtomicBool::new(false),
            forwarder: Forwarder::new(ForwarderConfig {
                idle_timeout: Duration::from_secs(30),
                ..Default::default()
            }),
            pushes: Default::default(),
            observations: Default::default(),
            instruments: Metrics::new()
                .map_err(|e| tracing::error!(%e,"Cannot register server instruments"))
                .ok(),
            wake: Default::default(),
        });
        seams.on_workload_end(Arc::new(|s, ended| {
            if let Ok(r) = runtime(s) {
                r.pushes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .finish(&ended.id);
            }
        }));
    }
    fn api(&self) -> Router<AppState> {
        Router::new().route("/metrics/query", post(metrics::query))
    }
    fn root(&self) -> Router<AppState> {
        Router::new()
            .route("/metrics", get(collect::scrape))
            .route("/internal/prometheus/sd", get(metrics::discovery))
            .route("/internal/metrics/pushed", get(metrics::pushed))
            .route("/internal/metrics/push", post(metrics::push))
            .route(
                "/internal/prom/{*path}",
                get(metrics::datasource).post(metrics::datasource),
            )
            .route("/grafana", any(grafana::proxy))
            .route("/grafana/", any(grafana::proxy))
            .route("/grafana/{*path}", any(grafana::proxy))
    }
    fn start(&self, s: &AppState) -> Vec<JoinHandle<()>> {
        let mut tasks = Vec::new();
        let Ok(r) = runtime(s) else { return tasks };
        if let Some(prom) = self.prometheus.clone() {
            let mut stop = s.shutdown_signal();
            let r = r.clone();
            tasks.push(tokio::spawn(async move {
                let probe = async {
                    loop {
                        let ok = prom.ready().await;
                        r.prom_ready.store(ok, Ordering::Release);
                        tokio::time::sleep(Duration::from_secs(if ok { 15 } else { 2 })).await;
                    }
                };
                tokio::select! {_=AppState::stopping(&mut stop)=>{},_=probe=>{}}
            }));
        }
        if let Some(g) = self.grafana.clone() {
            let mut stop = s.shutdown_signal();
            let s = s.clone();
            tasks.push(tokio::spawn(async move {
                tokio::select! {_=AppState::stopping(&mut stop)=>{},_=grafana::reconcile(s,r,g)=>{}}
            }));
        }
        tasks
    }
}
