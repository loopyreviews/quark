//! Services. A service is its owner's: other members neither see nor change it; admins may.

use axum::Json;
use axum::Router;
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use quark_model::{
    ApiError, Page, Service, ServicePatch, ServiceSpec, ServiceState, WorkloadEvent, ids,
};
use quark_store::{ServiceFilter, ServiceRow};

use crate::api::jobs::{LogQuery, text_stream};
use crate::api::{
    DryRun, invalid_field, list_scope, page_limit, parse_time_cursor, query_bool, query_pairs,
    time_cursor,
};
use crate::auth::{Auth, Reader, Writer};
use crate::error::{ApiResult, AppError, Body, Path, Query};
use crate::idempotency::idempotent;
use crate::state::AppState;
use crate::work::ops::{self, ServiceAction};
use crate::work::submit::{self, Outcome, Submitter};
use crate::work::{logs, views};

pub fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/services",
            post(create)
                .route_layer(from_fn_with_state(state.clone(), idempotent))
                .get(list),
        )
        .route(
            "/services/{service}",
            get(get_service).patch(patch).delete(remove),
        )
        .route("/services/{service}/stop", post(stop))
        .route("/services/{service}/start", post(start))
        .route("/services/{service}/restart", post(restart))
        .route("/services/{service}/logs", get(service_logs))
        .route("/services/{service}/events", get(events))
}

/// The live service `id` if the caller may see it. Someone else's is `not_found`, as if it did
/// not exist, so ids do not leak.
/// The live service a path segment names: an id, or the caller's service of that name. Another
/// member's service is not found, so its existence is not given away.
pub async fn load(state: &AppState, auth: &Auth, segment: &str) -> Result<ServiceRow, AppError> {
    let row = if quark_model::ids::is_id(quark_model::IdKind::Service, segment) {
        state.store.service_by_id(segment).await?
    } else {
        state.store.service_by_name(&auth.user.id, segment).await?
    };
    let row = row
        .filter(|s| s.deleted_at.is_none())
        .filter(|s| auth.is_admin() || s.user_id == auth.user.id);
    row.ok_or_else(|| ApiError::not_found(format!("service {segment}")).into())
}

async fn owner_of(state: &AppState, row: &ServiceRow) -> Result<quark_store::UserRow, AppError> {
    state
        .store
        .user_by_id(&row.user_id)
        .await?
        .ok_or_else(|| ApiError::not_found("service owner").into())
}

async fn create(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Query(q): Query<DryRun>,
    Body(spec): Body<ServiceSpec>,
) -> ApiResult<Response> {
    let actor = auth.actor();
    let who = Submitter {
        actor: &actor,
        owner: &auth.user,
        admin: auth.is_admin(),
    };
    match submit::submit_service(&state, &who, spec, q.dry_run).await? {
        Outcome::Created(s) => Ok((StatusCode::CREATED, Json(s)).into_response()),
        Outcome::DryRun(e) => Ok(Json(e).into_response()),
    }
}

async fn list(
    State(state): State<AppState>,
    Reader(auth): Reader,
    RawQuery(raw): RawQuery,
) -> ApiResult<Json<Page<Service>>> {
    let mut filter = ServiceFilter::default();
    let (mut user, mut all, mut limit, mut cursor) = (None, false, None, None);
    for (k, v) in query_pairs(raw.as_deref()) {
        match k.as_str() {
            "state" => filter.states.push(v.parse::<ServiceState>().map_err(|_| {
                invalid_field(
                    "state",
                    "invalid_state",
                    format!("{v} is not a service state."),
                )
            })?),
            "pipeline" => filter.pipeline = Some(v),
            "user" => user = Some(v),
            "all" => all = query_bool("all", &v)?,
            "limit" => {
                limit = Some(v.parse::<u32>().map_err(|_| {
                    invalid_field("limit", "invalid", "limit must be a whole number.")
                })?)
            }
            "cursor" => cursor = Some(v),
            _ => {}
        }
    }
    let scope = list_scope(&state, &auth, user.as_deref(), all, false).await?;
    filter.user_id = scope.map(|u| u.id);
    filter.limit = page_limit(limit)?;
    if let Some(c) = &cursor {
        filter.before = Some(parse_time_cursor(c)?);
    }
    let rows = state.store.list_services(&filter).await?;
    let next_cursor = (rows.len() == filter.limit as usize)
        .then(|| rows.last().map(|r| time_cursor(r.created_at, &r.id)))
        .flatten();
    let mut items = Vec::with_capacity(rows.len());
    for r in &rows {
        items.push(views::service_view(&state, r).await?);
    }
    Ok(Json(Page { items, next_cursor }))
}

async fn get_service(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(id): Path<String>,
) -> ApiResult<Json<Service>> {
    let row = load(&state, &auth, &id).await?;
    Ok(Json(views::service_view(&state, &row).await?))
}

async fn patch(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
    Query(q): Query<DryRun>,
    Body(p): Body<ServicePatch>,
) -> ApiResult<Response> {
    let row = load(&state, &auth, &id).await?;
    let owner = owner_of(&state, &row).await?;
    let actor = auth.actor();
    let who = Submitter {
        actor: &actor,
        owner: &owner,
        admin: auth.is_admin(),
    };
    match submit::patch_service(&state, &who, &row, p, q.dry_run).await? {
        Outcome::Created(s) => Ok(Json(s).into_response()),
        Outcome::DryRun(e) => Ok(Json(e).into_response()),
    }
}

async fn act(
    state: &AppState,
    auth: &Auth,
    id: &str,
    action: ServiceAction,
) -> ApiResult<Json<Service>> {
    let row = load(state, auth, id).await?;
    let row = ops::service_action(state, &auth.actor(), &row, action).await?;
    Ok(Json(views::service_view(state, &row).await?))
}

async fn stop(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<Json<Service>> {
    act(&state, &auth, &id, ServiceAction::Stop).await
}

async fn start(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<Json<Service>> {
    act(&state, &auth, &id, ServiceAction::Start).await
}

async fn restart(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<Json<Service>> {
    act(&state, &auth, &id, ServiceAction::Restart).await
}

async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let row = load(&state, &auth, &id).await?;
    ops::delete_service(&state, &auth.actor(), &row).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn events(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<WorkloadEvent>>> {
    let row = load(&state, &auth, &id).await?;
    Ok(Json(state.store.workload_events(&row.id).await?))
}

async fn service_logs(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(id): Path<String>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Response> {
    let row = load(&state, &auth, &id).await?;
    let how = q.reading()?;
    let pods: Vec<_> = state
        .store
        .pods_of(&row.id)
        .await?
        .into_iter()
        .filter(|p| p.ended_at.is_none())
        .filter(|p| q.replica.is_none_or(|r| r == p.index))
        .collect();
    if let Some(r) = q.replica
        && pods.is_empty()
    {
        return Err(invalid_field(
            "replica",
            "not_found",
            format!("The service has no running replica {r}."),
        ));
    }
    let prefix = q.replica.is_none() && pods.len() > 1;
    let sources = pods
        .iter()
        .map(|p| logs::Source {
            workload: row.id.clone(),
            namespace: ids::user_namespace(&row.owner),
            pod: p.name.clone(),
            prefix: prefix.then(|| format!("[r{}] ", p.index)),
        })
        .collect();
    Ok(text_stream(logs::read(&state, sources, how).await))
}
