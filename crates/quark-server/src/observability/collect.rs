//! Scrapes use the controller cache, never a fresh Kubernetes call.
use super::{Runtime, metrics, runtime};
use crate::{AppState, error::ApiResult, work::snapshot};
use axum::{
    extract::{MatchedPath, Request, State},
    http::HeaderMap,
    middleware::Next,
    response::Response,
};
use quark_kube::{ContainerState, PodObservation};
use quark_model::{JobState, Priority, Resources, ServiceState};
use quark_observe::Metrics;
use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
    time::Instant,
};

type Renderer = Arc<dyn Fn() -> String + Send + Sync>;
#[derive(Default)]
pub(super) struct Observations {
    running: RwLock<HashMap<String, u32>>,
    extra: RwLock<Vec<Renderer>>,
}

/// Register an additional Prometheus text renderer at module startup.
/// Its metric family names must be disjoint from the server's.
pub fn append_metrics(
    s: &AppState,
    render: impl Fn() -> String + Send + Sync + 'static,
) -> ApiResult<()> {
    runtime(s)?
        .observations
        .extra
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push(Arc::new(render));
    Ok(())
}

pub(crate) fn observe_pods(s: &AppState, pods: &[PodObservation]) {
    if let Ok(r) = runtime(s) {
        let current = pods
            .iter()
            .filter(|p| {
                p.deletion_timestamp.is_none() && matches!(p.state, ContainerState::Running { .. })
            })
            .map(|p| (p.name.clone(), p.restart_count))
            .collect();
        *r.observations
            .running
            .write()
            .unwrap_or_else(|e| e.into_inner()) = current;
    }
}

pub(crate) struct Pass(Arc<Runtime>, Instant);
impl Drop for Pass {
    fn drop(&mut self) {
        if let Some(m) = &self.0.instruments {
            m.scheduler_passes_total
                .with_label_values::<&str>(&[])
                .inc();
            m.scheduler_pass_duration_seconds
                .with_label_values::<&str>(&[])
                .observe(self.1.elapsed().as_secs_f64());
        }
    }
}
pub(crate) fn scheduler_pass(s: &AppState) -> Option<Pass> {
    Some(Pass(runtime(s).ok()?, Instant::now()))
}

pub(crate) async fn api_middleware(
    State(s): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let route = req.extensions().get::<MatchedPath>().cloned();
    let method = req.method().clone();
    let start = Instant::now();
    // Module::api has no state argument. This layer runs inside the API
    // prefix, with the state needed by the core's create replay middleware.
    let resp = if method == http::Method::POST && req.uri().path() == "/dashboards" {
        crate::idempotency::idempotent(State(s.clone()), req, next).await
    } else {
        next.run(req).await
    };
    if let Some(r) = s.extensions.get::<Runtime>()
        && let Some(m) = &r.instruments
    {
        let method = match method.as_str() {
            v @ ("GET" | "HEAD" | "PUT" | "POST" | "DELETE" | "PATCH" | "OPTIONS") => v,
            _ => "OTHER",
        };
        let path = route.as_ref().map_or("unknown", MatchedPath::as_str);
        m.api_requests_total
            .with_label_values(&[method, path, resp.status().as_str()])
            .inc();
        m.api_request_duration_seconds
            .with_label_values(&[method, path])
            .observe(start.elapsed().as_secs_f64());
    }
    resp
}

fn amounts(res: Resources) -> [(&'static str, f64); 3] {
    [
        ("cores", res.cpu.cores()),
        ("bytes", res.memory.mib() as f64 * 1048576.),
        ("gpus", res.gpu.into()),
    ]
}

pub(super) async fn scrape(State(s): State<AppState>, h: HeaderMap) -> ApiResult<Response> {
    metrics::authorize(&s, &h)?;
    let r = runtime(&s)?;
    // A fresh registry for gauges removes vanished workloads, users and nodes
    // without racing concurrent scrapes or resetting process counters.
    let m = Metrics::new().map_err(anyhow::Error::from)?;
    let world = snapshot::world(&s).await?;
    let snap = &world.snap;
    for owner in snap.owners.keys() {
        for state in JobState::ALL {
            m.jobs
                .with_label_values(&[owner.as_str(), state.as_str()])
                .set(0.);
        }
        for state in ServiceState::ALL {
            m.services
                .with_label_values(&[owner.as_str(), state.as_str()])
                .set(0.);
        }
        if let Some(summary) = quark_sched::usage_summary(owner, snap) {
            m.owner_cu_rate
                .with_label_values(&[owner])
                .set(summary.rate.0);
            for (name, w) in [("week", summary.week), ("month", summary.month)] {
                m.cu_used
                    .with_label_values(&[owner.as_str(), name])
                    .set(w.used.0);
                if let Some(limit) = w.limit {
                    m.cu_limit
                        .with_label_values(&[owner.as_str(), name])
                        .set(limit.0);
                }
            }
        }
    }
    for (kind, owner, state, count) in s.store.workload_counts().await? {
        let gauge = if kind == "job" { &m.jobs } else { &m.services };
        gauge.with_label_values(&[owner, state]).set(count as f64);
    }
    for (owner, units) in s.store.settled_units().await? {
        m.cu_consumed_total
            .with_label_values(&[owner])
            .inc_by(units);
    }
    for pool in snap.nodes.iter().map(|n| n.pool.as_str()).chain(["any"]) {
        for p in Priority::ALL {
            m.queue_depth.with_label_values(&[p.as_str(), pool]).set(0.);
        }
    }
    let mut names = HashMap::new();
    for j in &world.jobs {
        if j.state == JobState::Queued {
            let pool = j.spec.pool.as_deref().unwrap_or("any");
            let bucket = if pool == "any" || snap.nodes.iter().any(|n| n.pool == pool) {
                pool
            } else {
                "unknown"
            };
            m.queue_depth
                .with_label_values(&[j.spec.priority.as_str(), bucket])
                .inc();
        }
        names.insert(j.id.as_str(), (&j.spec.name, &j.spec.pipeline));
    }
    for n in &snap.nodes {
        let node = quark_sched::node_view(n, snap);
        m.node_cu_rate
            .with_label_values(&[&node.name])
            .set(node.rate.0);
        for (category, res) in [
            ("allocatable", node.allocatable),
            ("reserve", node.reserve),
            ("free", node.free),
            ("allocated", node.allocated),
        ] {
            for (resource, value) in amounts(res) {
                m.node_resources
                    .with_label_values(&[node.name.as_str(), resource, category])
                    .set(value);
            }
        }
    }
    let services = s.store.tended_services().await?;
    for v in &services {
        names.insert(&v.id, (&v.spec.name, &v.spec.pipeline));
    }
    let spent: HashMap<_, _> = s.store.running_units(snap.now).await?.into_iter().collect();
    {
        let running = r
            .observations
            .running
            .read()
            .unwrap_or_else(|e| e.into_inner());
        for p in &world.pods {
            let Some(restarts) = running.get(&p.name) else {
                continue;
            };
            let Some((name, pipeline)) = names.get(p.workload_id.as_str()) else {
                continue;
            };
            let (owner, kind, id, name, group, pod) = (
                p.owner.as_str(),
                p.kind.as_str(),
                p.workload_id.as_str(),
                name.as_str(),
                pipeline.as_deref().unwrap_or_default(),
                p.name.as_str(),
            );
            m.running_pods.with_label_values(&[owner, &p.node]).inc();
            m.pod_info
                .with_label_values(&[owner, kind, id, name, group, pod, &p.node])
                .set(1.);
            m.pod_restarts
                .with_label_values(&[owner, kind, id, name, group, pod])
                .set((*restarts).into());
            for (resource, value) in amounts(p.resources) {
                m.pod_limit
                    .with_label_values(&[owner, kind, id, name, group, pod, resource])
                    .set(value);
            }
            m.workload_cu_used
                .with_label_values(&[owner, kind, id, name, group])
                .set(spent.get(id).copied().unwrap_or_default());
        }
    }
    if let Some(bytes) = crate::images::stored_bytes(&s).await {
        m.registry_bytes
            .with_label_values::<&str>(&[])
            .set(bytes as f64);
    }
    let mut output = m.render().map_err(anyhow::Error::from)?;
    if let Some(instruments) = &r.instruments {
        output.push_str(&instruments.render().map_err(anyhow::Error::from)?);
    }
    let extra = r
        .observations
        .extra
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    for render in extra {
        output.push_str(&render());
        output.push('\n');
    }
    Ok(metrics::text(output))
}
