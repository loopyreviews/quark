//! Manifests and pipelines. A pipeline is everything with the same owner and pipeline name: a
//! query over jobs, services and the manifest parts modules own, not a record of its own.
//!
//! Read, a pipeline is its newest work: one job per stage. A job that was submitted again under
//! its name, or whose pipeline was applied again, is superseded and is not the pipeline's any
//! more, so a pipeline that failed and was fixed does not stay failed. Cancelling and deleting
//! still reach every job that carries the name.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use quark_model::{ApiError, AuditOutcome, CuInfo, JobState, Manifest, Page, Pipeline};
use quark_store::UserRow;
use serde::Deserialize;

use crate::api::{bad_cursor, list_scope, page_limit};
use crate::auth::{Auth, Reader, Writer};
use crate::error::{ApiResult, AppError, Body, Path, Query};
use crate::idempotency::idempotent;
use crate::state::AppState;
use crate::work::ops::{self, ServiceAction};
use crate::work::submit::{self, ApplyOutcome, Submitter};
use crate::work::{logs, views};

pub fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/apply",
            post(apply).route_layer(from_fn_with_state(state.clone(), idempotent)),
        )
        .route("/pipelines", get(list))
        .route("/pipelines/{name}", get(get_pipeline).delete(remove))
        .route("/pipelines/{name}/cancel", post(cancel))
}

#[derive(Debug, Default, Deserialize)]
struct ApplyQuery {
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    replace: bool,
}

async fn apply(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Query(q): Query<ApplyQuery>,
    Body(manifest): Body<Manifest>,
) -> ApiResult<Response> {
    let actor = auth.actor();
    let who = Submitter {
        actor: &actor,
        owner: &auth.user,
        admin: auth.is_admin(),
    };
    match submit::apply(&state, &who, manifest, q.dry_run, q.replace).await? {
        ApplyOutcome::Applied(a) => Ok((StatusCode::CREATED, Json(*a)).into_response()),
        ApplyOutcome::DryRun(p) => Ok(Json(*p).into_response()),
    }
}

/// Everything `owner`'s pipeline `name` holds, or `None` if it holds nothing.
pub async fn build(
    state: &AppState,
    owner: &UserRow,
    name: &str,
) -> anyhow::Result<Option<Pipeline>> {
    let job_rows = state.store.current_pipeline_jobs(&owner.id, name).await?;
    let service_rows: Vec<_> = state
        .store
        .pipeline_services(&owner.id, name)
        .await?
        .into_iter()
        .filter(|s| s.deleted_at.is_none())
        .collect();
    let mut p = Pipeline {
        name: name.to_string(),
        owner: owner.username.clone(),
        owner_avatar_url: owner.avatar_url(),
        state: String::new(),
        jobs: Vec::new(),
        services: Vec::new(),
        dashboards: Vec::new(),
        controls: Vec::new(),
        cu: CuInfo::default(),
        created_at: state.now(),
    };
    for j in &job_rows {
        let job = views::job_view(state, j, true).await?;
        p.created_at = p.created_at.min(j.submitted_at);
        p.cu.used += job.cu.used;
        p.cu.reserved += job.cu.reserved;
        if j.state.is_active() {
            p.cu.rate += job.cu.rate;
        }
        p.jobs.push(job);
    }
    for s in &service_rows {
        let svc = views::service_view(state, s).await?;
        p.created_at = p.created_at.min(s.created_at);
        p.cu.used += svc.cu.used;
        p.cu.reserved += svc.cu.reserved;
        if s.state.is_active() {
            p.cu.rate += svc.cu.rate;
        }
        p.services.push(svc);
    }
    for part in state.seams.manifest_parts() {
        part.list(state, owner, name, &mut p).await?;
    }
    if p.jobs.is_empty()
        && p.services.is_empty()
        && p.dashboards.is_empty()
        && p.controls.is_empty()
    {
        return Ok(None);
    }
    let states: Vec<JobState> = job_rows.iter().map(|j| j.state).collect();
    p.state = if states.iter().any(|s| !s.is_terminal()) || states.is_empty() {
        "running"
    } else if states
        .iter()
        .any(|s| matches!(s, JobState::Failed | JobState::TimedOut))
    {
        "failed"
    } else if states.contains(&JobState::Cancelled) {
        "cancelled"
    } else {
        "succeeded"
    }
    .to_string();
    Ok(Some(p))
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    user: Option<String>,
    #[serde(default)]
    all: bool,
    limit: Option<u32>,
    cursor: Option<String>,
}

async fn list(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Page<Pipeline>>> {
    let scope = list_scope(&state, &auth, q.user.as_deref(), q.all, false).await?;
    let limit = page_limit(q.limit)? as usize;
    let offset = match &q.cursor {
        Some(c) => String::from_utf8(URL_SAFE_NO_PAD.decode(c).map_err(|_| bad_cursor())?)
            .ok()
            .and_then(|s| {
                s.strip_prefix("offset:")
                    .and_then(|n| n.parse::<usize>().ok())
            })
            .ok_or_else(bad_cursor)?,
        None => 0,
    };
    let names = state
        .store
        .pipelines(scope.as_ref().map(|u| u.id.as_str()))
        .await?;
    let mut items = Vec::new();
    for (user_id, name, _) in names.iter().skip(offset).take(limit) {
        let owner = match &scope {
            Some(u) => u.clone(),
            None => match state.store.user_by_id(user_id).await? {
                Some(u) => u,
                None => continue,
            },
        };
        if let Some(p) = build(&state, &owner, name).await? {
            items.push(p);
        }
    }
    let next_cursor = (names.len() > offset + limit)
        .then(|| URL_SAFE_NO_PAD.encode(format!("offset:{}", offset + limit)));
    Ok(Json(Page { items, next_cursor }))
}

#[derive(Debug, Default, Deserialize)]
struct OneQuery {
    user: Option<String>,
}

async fn owner_for(state: &AppState, auth: &Auth, user: Option<&str>) -> Result<UserRow, AppError> {
    Ok(list_scope(state, auth, user, false, false)
        .await?
        .unwrap_or_else(|| auth.user.clone()))
}

async fn get_pipeline(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(name): Path<String>,
    Query(q): Query<OneQuery>,
) -> ApiResult<Json<Pipeline>> {
    let owner = owner_for(&state, &auth, q.user.as_deref()).await?;
    build(&state, &owner, &name)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("pipeline {name}")).into())
}

async fn cancel(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(name): Path<String>,
    Query(q): Query<OneQuery>,
) -> ApiResult<Json<Pipeline>> {
    let owner = owner_for(&state, &auth, q.user.as_deref()).await?;
    let actor = auth.actor();
    let jobs = state.store.pipeline_jobs(&owner.id, &name).await?;
    let services = state.store.pipeline_services(&owner.id, &name).await?;
    if jobs.is_empty() && services.iter().all(|s| s.deleted_at.is_some()) {
        return Err(ApiError::not_found(format!("pipeline {name}")).into());
    }
    for j in jobs.iter().filter(|j| !j.state.is_terminal()) {
        ops::cancel_job(&state, &actor, j).await?;
    }
    for s in services.iter().filter(|s| s.deleted_at.is_none()) {
        ops::service_action(&state, &actor, s, ServiceAction::Stop).await?;
    }
    state
        .audit(
            &actor,
            "pipeline.cancel",
            Some(&name),
            AuditOutcome::Ok,
            format!("Cancelled pipeline {name} of {}.", owner.username),
        )
        .await;
    state
        .hub
        .changed("pipelines", Some(&name), Some(&owner.username));
    build(&state, &owner, &name)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("pipeline {name}")).into())
}

async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(name): Path<String>,
    Query(q): Query<OneQuery>,
) -> ApiResult<StatusCode> {
    let owner = owner_for(&state, &auth, q.user.as_deref()).await?;
    let actor = auth.actor();
    let now = state.now();
    let jobs = state.store.pipeline_jobs(&owner.id, &name).await?;
    let services: Vec<_> = state
        .store
        .pipeline_services(&owner.id, &name)
        .await?
        .into_iter()
        .filter(|s| s.deleted_at.is_none())
        .collect();
    // A pipeline of only dashboards or controls has neither jobs nor services, and is still one.
    if jobs.is_empty() && services.is_empty() && build(&state, &owner, &name).await?.is_none() {
        return Err(ApiError::not_found(format!("pipeline {name}")).into());
    }
    let mut tx = state.store.begin().await?;
    let message = format!("Removed with its pipeline by {}.", actor.name);
    for j in &jobs {
        if j.state.is_terminal() {
            tx.delete_job(&j.id).await?;
        } else {
            ops::remove_job_in(&mut tx, j, &message, now).await?;
        }
    }
    for s in &services {
        tx.delete_service(&s.id, now).await?;
        tx.add_event(&s.id, now, "deleted", &message).await?;
    }
    for part in state.seams.manifest_parts() {
        part.remove(&state, &owner, &name, &mut tx).await?;
    }
    tx.commit().await?;
    for j in jobs.iter().filter(|j| j.state.is_terminal()) {
        logs::forget(&state, &j.id).await;
    }
    for s in &services {
        ops::service_removed(&state, s);
    }
    state
        .audit(
            &actor,
            "pipeline.delete",
            Some(&name),
            AuditOutcome::Ok,
            format!(
                "Removed pipeline {name} of {}: {} jobs and {} services.",
                owner.username,
                jobs.len(),
                services.len()
            ),
        )
        .await;
    state
        .hub
        .changed("pipelines", Some(&name), Some(&owner.username));
    state.hub.changed("jobs", None, Some(&owner.username));
    state.hub.changed("queue", None, None);
    state.wake.jobs();
    Ok(StatusCode::NO_CONTENT)
}
