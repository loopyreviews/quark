//! Authentication boundaries for exporters, pushed samples and datasource requests.
use super::{Runtime, runtime};
use crate::{
    AppState,
    auth::{Reader, secrets},
    error::{ApiResult, AppError, Body, Query},
    middleware::BODY_LIMIT,
    seams,
};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use quark_model::{ApiError, DashboardTarget, ErrorCode, MetricQuery, MetricResult, Role};
use quark_observe::{
    DATASOURCE_HEADER, PromError, Prometheus, PushError, PushStore, QueryError, Target, Viewer,
    Workload, http_sd, substitute,
};
use std::{net::SocketAddr, time::Instant};

#[derive(Default)]
pub(super) struct Pushed {
    store: PushStore,
    // Detect an end racing the database lookup without holding a lock over I/O.
    generation: u64,
}
impl Pushed {
    pub(super) fn finish(&mut self, id: &str) {
        self.generation = self.generation.wrapping_add(1);
        self.store.finish(id, Instant::now());
    }
}
fn single<'a>(h: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut entries = h.get_all(key).iter();
    let value = entries.next()?.to_str().ok()?;
    entries.next().is_none().then_some(value)
}
fn bearer(h: &HeaderMap) -> Option<&str> {
    let (scheme, value) = single(h, "authorization")?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(value)
}
fn denied(hint: &str) -> AppError {
    ApiError::new(
        ErrorCode::Unauthenticated,
        "This endpoint requires its own credential.",
    )
    .hint(hint)
    .into()
}
pub(super) fn authorize(s: &AppState, h: &HeaderMap) -> ApiResult<()> {
    let token = s
        .config
        .metrics
        .token
        .as_ref()
        .map(|t| t.expose().to_owned())
        .unwrap_or_else(|| hex::encode(s.keys.subkey("prometheus scrape")));
    if bearer(h).is_some_and(|t| secrets::same(&token, t)) {
        Ok(())
    } else {
        Err(denied(
            "Check QUARK_METRICS_TOKEN in the Prometheus configuration.",
        ))
    }
}
pub(super) fn text(output: String) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        output,
    )
        .into_response()
}
pub(super) async fn discovery(
    State(s): State<AppState>,
    h: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    authorize(&s, &h)?;
    let pods = seams::running_pods(&s).await.map_err(|e| {
        tracing::warn!(%e,"Cannot discover running pods");
        ApiError::unavailable("Pod discovery failed.")
            .hint("Check connectivity to the cluster API.")
    })?;
    let targets: Vec<_> = pods
        .into_iter()
        .filter_map(|p| {
            let m = p.metrics?;
            let ip = p.address?.parse().ok()?;
            Some(Target {
                address: SocketAddr::new(ip, m.port).to_string(),
                path: m.path,
                interval: m.interval.secs(),
                workload: Workload {
                    owner: p.owner,
                    id: p.workload_id,
                    name: p.name,
                    pipeline: p.pipeline,
                },
            })
        })
        .collect();
    Ok(Json(http_sd(&targets)))
}

async fn body(req: Request) -> ApiResult<bytes::Bytes> {
    axum::body::to_bytes(req.into_body(), BODY_LIMIT)
        .await
        .map_err(|_| AppError::too_large(BODY_LIMIT))
}
pub(super) async fn push(State(s): State<AppState>, req: Request) -> ApiResult<StatusCode> {
    let invalid = || denied("Use QUARK_METRICS_TOKEN from a running workload.");
    let id = bearer(req.headers())
        .and_then(|v| seams::verify_metrics_token(&s.keys, v))
        .ok_or_else(invalid)?;
    let data = body(req).await?;
    let r = runtime(&s)?;
    for _ in 0..3 {
        let generation = r
            .pushes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation;
        let w = if id.starts_with("j-") {
            let j = s
                .store
                .job_by_id(&id)
                .await?
                .filter(|j| j.state.is_active())
                .ok_or_else(invalid)?;
            Workload {
                owner: j.owner,
                id: j.id,
                name: j.spec.name,
                pipeline: j.spec.pipeline,
            }
        } else {
            let v = s
                .store
                .service_by_id(&id)
                .await?
                .filter(|v| v.deleted_at.is_none() && v.state.is_active())
                .ok_or_else(invalid)?;
            Workload {
                owner: v.owner,
                id: v.id,
                name: v.spec.name,
                pipeline: v.spec.pipeline,
            }
        };
        let mut pushes = r.pushes.lock().unwrap_or_else(|e| e.into_inner());
        if pushes.generation != generation {
            continue;
        }
        pushes
            .store
            .push(&w, &data, Instant::now())
            .map_err(|e| match e {
                PushError::Invalid { .. } => ApiError::invalid(e.to_string()),
                PushError::Limit { .. } => ApiError::quota(e.to_string())
                    .hint("Reduce the number or size of the series and labels."),
            })?;
        return Ok(StatusCode::NO_CONTENT);
    }
    Err(ApiError::unavailable("Workloads changed during the push.")
        .hint("Retry the batch shortly.")
        .into())
}
pub(super) async fn pushed(State(s): State<AppState>, h: HeaderMap) -> ApiResult<Response> {
    authorize(&s, &h)?;
    let r = runtime(&s)?;
    let output = r
        .pushes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .store
        .render(Instant::now());
    Ok(text(output))
}

fn prom(r: &Runtime) -> ApiResult<&Prometheus> {
    r.prom.as_ref().ok_or_else(|| {
        ApiError::not_configured("Prometheus is disabled.")
            .hint("Set QUARK_PROMETHEUS_URL to the Prometheus address.")
            .into()
    })
}
fn failure(e: PromError) -> AppError {
    match e {
        PromError::Unavailable => ApiError::unavailable(e.to_string())
            .hint("Check QUARK_PROMETHEUS_URL and the Prometheus sidecar."),
        PromError::Confinement(QueryError::Denied) => {
            ApiError::forbidden("This Prometheus endpoint is unavailable to dashboards.")
        }
        _ => ApiError::invalid(e.to_string()),
    }
    .into()
}

pub(super) async fn query(
    State(s): State<AppState>,
    Reader(a): Reader,
    Query(mut target): Query<DashboardTarget>,
    Body(mut q): Body<MetricQuery>,
) -> ApiResult<Json<MetricResult>> {
    let r = runtime(&s)?;
    let client = prom(&r)?;
    super::dashboards::resolve(&s, &a.user, &mut target, None)
        .await?
        .map_err(|v| ApiError::validation(vec![v]))?;
    q.query = substitute(&target, &q.query).map_err(|e| ApiError::invalid(e.to_string()))?;
    let viewer = Viewer {
        username: a.username(),
        role: if a.is_admin() {
            Role::Admin
        } else {
            Role::Member
        },
    };
    Ok(Json(client.query(viewer, &q).await.map_err(failure)?))
}
pub(super) fn secret(s: &AppState) -> String {
    hex::encode(s.keys.subkey("grafana datasource"))
}
pub(super) async fn datasource(State(s): State<AppState>, req: Request) -> ApiResult<Response> {
    if !single(req.headers(), DATASOURCE_HEADER).is_some_and(|v| secrets::same(v, &secret(&s))) {
        return Err(denied("Check the provisioned Grafana data source."));
    }
    let invalid = || ApiError::forbidden("Grafana must supply one active Quark username.");
    let name = single(req.headers(), "x-grafana-user").ok_or_else(invalid)?;
    let user = s
        .store
        .user_by_username(name)
        .await?
        .filter(|u| u.is_active())
        .ok_or_else(invalid)?;
    let viewer = Viewer {
        username: &user.username,
        role: user.role,
    };
    let mut params = crate::api::query_pairs(req.uri().query());
    let path = req
        .uri()
        .path()
        .strip_prefix("/internal/prom")
        .ok_or_else(|| ApiError::forbidden("Use the internal Prometheus read API."))?
        .to_owned();
    params.extend(url::form_urlencoded::parse(&body(req).await?).into_owned());
    let r = runtime(&s)?;
    let output = prom(&r)?
        .datasource(viewer, &path, params)
        .await
        .map_err(failure)?;
    Ok(([(header::CONTENT_TYPE, "application/json")], output).into_response())
}
