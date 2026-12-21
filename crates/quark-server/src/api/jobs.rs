//! Jobs and the queue.
//!
//! Everyone may read everyone's jobs and the queue, since the queue is shared; other people's jobs
//! come back without their environment, secrets, command and arguments, and their logs are the
//! owner's and admins' only. Changing a job is for its owner and admins.

use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body as HttpBody;
use axum::extract::{RawQuery, State};
use axum::http::{StatusCode, header};
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures::StreamExt as _;
use quark_model::ids::{IdKind, is_id};
use quark_model::{
    ApiError, AuditOutcome, DurationSecs, Estimate, Job, JobPatch, JobSpec, JobState, Page, Queue,
    Violation, WorkloadEvent, ids,
};
use quark_store::{JobChanges, JobFilter, JobRow};
use serde::Deserialize;

use crate::api::{
    DryRun, invalid_field, list_scope, owner_or_admin, page_limit, parse_time_cursor, query_bool,
    query_pairs, time_cursor,
};
use crate::auth::{Auth, Reader, Writer};
use crate::error::{ApiResult, AppError, Body, Path, Query};
use crate::idempotency::idempotent;
use crate::state::AppState;
use crate::work::submit::{self, Outcome, Submitter};
use crate::work::{logs, ops, snapshot, views};

pub fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/jobs",
            post(submit)
                .route_layer(from_fn_with_state(state.clone(), idempotent))
                .get(list),
        )
        .route("/estimate", post(estimate))
        .route("/jobs/{job}", get(get_job).patch(patch).delete(remove))
        .route("/jobs/{job}/cancel", post(cancel))
        .route(
            "/jobs/{job}/retry",
            post(retry).route_layer(from_fn_with_state(state.clone(), idempotent)),
        )
        .route("/jobs/{job}/logs", get(job_logs))
        .route("/jobs/{job}/events", get(events))
        .route("/queue", get(queue))
}

fn submitter<'a>(auth: &'a Auth, actor: &'a crate::audit::Actor) -> Submitter<'a> {
    Submitter {
        actor,
        owner: &auth.user,
        admin: auth.is_admin(),
    }
}

/// The job `id`, or `not_found`.
/// The job a path segment names: an id, or the caller's newest job of that name.
pub async fn load(state: &AppState, auth: &Auth, segment: &str) -> Result<JobRow, AppError> {
    let row = if quark_model::ids::is_id(quark_model::IdKind::Job, segment) {
        state.store.job_by_id(segment).await?
    } else {
        state.store.newest_job_named(&auth.user.id, segment).await?
    };
    row.ok_or_else(|| ApiError::not_found(format!("job {segment}")).into())
}

fn reveal(auth: &Auth, job: &JobRow) -> bool {
    auth.is_admin() || auth.user.id == job.user_id
}

async fn submit(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Query(q): Query<DryRun>,
    Body(spec): Body<JobSpec>,
) -> ApiResult<Response> {
    let actor = auth.actor();
    match submit::submit_job(&state, &submitter(&auth, &actor), spec, q.dry_run).await? {
        Outcome::Created(job) => Ok((StatusCode::CREATED, Json(job)).into_response()),
        Outcome::DryRun(e) => Ok(Json(e).into_response()),
    }
}

async fn estimate(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Body(spec): Body<JobSpec>,
) -> ApiResult<Json<Estimate>> {
    let actor = auth.actor();
    Ok(Json(
        submit::estimate_job(&state, &submitter(&auth, &actor), spec).await?,
    ))
}

async fn list(
    State(state): State<AppState>,
    Reader(auth): Reader,
    RawQuery(raw): RawQuery,
) -> ApiResult<Json<Page<Job>>> {
    let mut filter = JobFilter::default();
    let (mut user, mut all, mut limit, mut cursor) = (None, false, None, None);
    for (k, v) in query_pairs(raw.as_deref()) {
        match k.as_str() {
            "state" => match v.as_str() {
                "active" => {
                    filter
                        .states
                        .extend([JobState::Queued, JobState::Starting, JobState::Running])
                }
                "finished" => filter
                    .states
                    .extend(JobState::ALL.into_iter().filter(|s| s.is_terminal())),
                s => filter.states.push(s.parse().map_err(|_| {
                    invalid_field("state", "invalid_state", format!("{s} is not a job state."))
                })?),
            },
            "name" => filter.name = Some(v),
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
    // The queue is shared: anyone may list anyone's jobs, redacted.
    let scope = list_scope(&state, &auth, user.as_deref(), all, true).await?;
    filter.user_id = scope.map(|u| u.id);
    filter.limit = page_limit(limit)?;
    if let Some(c) = &cursor {
        filter.before = Some(parse_time_cursor(c)?);
    }
    let rows = state.store.list_jobs(&filter).await?;
    let next_cursor = (rows.len() == filter.limit as usize)
        .then(|| rows.last().map(|r| time_cursor(r.submitted_at, &r.id)))
        .flatten();
    let mut items = Vec::with_capacity(rows.len());
    for r in &rows {
        items.push(views::job_view(&state, r, reveal(&auth, r)).await?);
    }
    Ok(Json(Page { items, next_cursor }))
}

async fn get_job(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(id): Path<String>,
) -> ApiResult<Json<Job>> {
    let job = load(&state, &auth, &id).await?;
    Ok(Json(
        views::job_view(&state, &job, reveal(&auth, &job)).await?,
    ))
}

async fn patch(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
    Body(p): Body<JobPatch>,
) -> ApiResult<Json<Job>> {
    let job = load(&state, &auth, &id).await?;
    // From here on the id, whether the path named the job by id or by name.
    let id = job.id.clone();
    owner_or_admin(
        &state,
        &auth,
        &job.user_id,
        &format!("PATCH /api/v1/jobs/{id}"),
        "job",
    )
    .await?;
    if job.state != JobState::Queued {
        return Err(ApiError::conflict(format!(
            "The job {id} is {}; only a queued job can be changed.",
            job.state.as_str()
        ))
        .into());
    }
    let owner = state
        .store
        .user_by_id(&job.user_id)
        .await?
        .ok_or_else(|| AppError::from(ApiError::not_found("job owner")))?;
    let policy = state.policy_of(&owner);
    let mut violations = Vec::new();
    if let Some(priority) = p.priority
        && priority > job.spec.priority
        && priority > policy.max_priority
        && !auth.is_admin()
    {
        violations.push(Violation::new(
            "priority",
            "priority_over_limit",
            format!(
                "The highest priority this job's owner may use is {}.",
                policy.max_priority.as_str()
            ),
        ));
    }
    if !violations.is_empty() {
        return Err(ApiError::policy(violations).into());
    }
    let after = match &p.after {
        Some(names) => {
            let mut ids_out = Vec::new();
            let mut bad = Vec::new();
            for (i, a) in names.iter().enumerate() {
                let found = if is_id(IdKind::Job, a) {
                    state
                        .store
                        .job_by_id(a)
                        .await?
                        .filter(|j| auth.is_admin() || j.user_id == job.user_id)
                } else {
                    state.store.newest_job_named(&job.user_id, a).await?
                };
                match found {
                    Some(j) if j.id == job.id => bad.push(Violation::new(
                        format!("after[{i}]"),
                        "self",
                        "A job cannot wait for itself.",
                    )),
                    Some(j) => ids_out.push(j.id),
                    None => bad.push(Violation::new(
                        format!("after[{i}]"),
                        "not_found",
                        format!("There is no job {a} to wait for."),
                    )),
                }
            }
            if !bad.is_empty() {
                return Err(ApiError::validation(bad).into());
            }
            Some(ids_out)
        }
        None => None,
    };
    let changed = state
        .store
        .patch_job(
            &id,
            &JobChanges {
                priority: p.priority,
                after,
                held: p.held,
            },
        )
        .await?;
    if !changed {
        return Err(ApiError::conflict(format!(
            "The job {id} started before it could be changed."
        ))
        .into());
    }
    let mut what = Vec::new();
    if let Some(pr) = p.priority {
        what.push(format!("priority {}", pr.as_str()));
    }
    if p.after.is_some() {
        what.push("dependencies".to_string());
    }
    if let Some(h) = p.held {
        what.push(if h {
            "held".into()
        } else {
            "released".to_string()
        });
    }
    let summary = format!("Changed: {}.", what.join(", "));
    state
        .store
        .add_event(&id, state.now(), "changed", &summary)
        .await?;
    state
        .audit(
            &auth.actor(),
            "job.update",
            Some(&id),
            AuditOutcome::Ok,
            summary,
        )
        .await;
    state.hub.changed("jobs", Some(&id), Some(&job.owner));
    state.hub.changed("queue", None, None);
    state.wake.jobs();
    let job = load(&state, &auth, &id).await?;
    Ok(Json(views::job_view(&state, &job, true).await?))
}

async fn cancel(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<Json<Job>> {
    let job = load(&state, &auth, &id).await?;
    owner_or_admin(
        &state,
        &auth,
        &job.user_id,
        &format!("POST /api/v1/jobs/{id}/cancel"),
        "job",
    )
    .await?;
    let job = ops::cancel_job(&state, &auth.actor(), &job).await?;
    Ok(Json(views::job_view(&state, &job, true).await?))
}

async fn retry(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<(StatusCode, Json<Job>)> {
    let job = load(&state, &auth, &id).await?;
    owner_or_admin(
        &state,
        &auth,
        &job.user_id,
        &format!("POST /api/v1/jobs/{id}/retry"),
        "job",
    )
    .await?;
    let owner = state
        .store
        .user_by_id(&job.user_id)
        .await?
        .ok_or_else(|| AppError::from(ApiError::not_found("job owner")))?;
    let actor = auth.actor();
    let who = Submitter {
        actor: &actor,
        owner: &owner,
        admin: auth.is_admin(),
    };
    let new = ops::retry_job(&state, &who, &job).await?;
    Ok((StatusCode::CREATED, Json(new)))
}

async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let job = load(&state, &auth, &id).await?;
    owner_or_admin(
        &state,
        &auth,
        &job.user_id,
        &format!("DELETE /api/v1/jobs/{id}"),
        "job",
    )
    .await?;
    ops::delete_job(&state, &auth.actor(), &job).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn events(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<WorkloadEvent>>> {
    let job = load(&state, &auth, &id).await?;
    Ok(Json(state.store.workload_events(&job.id).await?))
}

/// Log query parameters shared by jobs and services.
#[derive(Debug, Default, Deserialize)]
pub struct LogQuery {
    pub worker: Option<u32>,
    pub replica: Option<u32>,
    pub attempt: Option<u32>,
    pub tail: Option<u32>,
    pub since: Option<String>,
    #[serde(default)]
    pub timestamps: bool,
    #[serde(default)]
    pub follow: bool,
}

impl LogQuery {
    /// How to read, checked.
    pub fn reading(&self) -> Result<logs::Reading, AppError> {
        let since = match &self.since {
            Some(s) => Some(Duration::from_secs(
                s.parse::<DurationSecs>()
                    .map_err(|e| {
                        invalid_field(
                            "since",
                            "invalid_duration",
                            crate::api::sentence(&e.to_string()),
                        )
                    })?
                    .secs(),
            )),
            None => None,
        };
        Ok(logs::Reading {
            follow: self.follow,
            tail: self.tail,
            since,
            timestamps: self.timestamps,
        })
    }
}

/// A streamed `text/plain` response.
pub fn text_stream(stream: logs::LogBytes) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        HttpBody::from_stream(stream),
    )
        .into_response()
}

async fn job_logs(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(id): Path<String>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Response> {
    let job = load(&state, &auth, &id).await?;
    if !reveal(&auth, &job) {
        return Err(
            ApiError::forbidden("Only the job's owner and admins can read its logs.").into(),
        );
    }
    let how = q.reading()?;
    if let Some(w) = q.worker
        && w >= job.spec.workers
    {
        return Err(invalid_field(
            "worker",
            "out_of_range",
            format!("The job has {} workers, numbered from 0.", job.spec.workers),
        ));
    }
    let st = state.clone();
    let stream = async_stream::stream! {
        let mut job = job;
        let mut how = how;
        // The last attempt whose log was sent. A reader who follows a job, and names no
        // attempt, is sent each attempt in turn: a retry's log follows the failed attempt's.
        let mut sent = 0;
        let in_turn = how.follow && q.attempt.is_none();
        loop {
            if in_turn {
                // Wait for an attempt to read: the first, or the one a retry brings.
                let mut stop = st.shutdown_signal();
                while job.attempt <= sent && !job.state.is_terminal() {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        _ = crate::state::AppState::stopping(&mut stop) => return,
                    }
                    match st.store.job_by_id(&job.id).await {
                        Ok(Some(j)) => job = j,
                        _ => return,
                    }
                }
            }
            let attempt = q.attempt.unwrap_or(job.attempt);
            if attempt <= sent {
                return;
            }
            let ns = ids::user_namespace(&job.owner);
            let workers: Vec<u32> = match q.worker {
                Some(w) => vec![w],
                None => (0..job.spec.workers).collect(),
            };
            let prefix = q.worker.is_none() && job.spec.workers > 1;
            let sources = workers
                .into_iter()
                .map(|w| logs::Source {
                    workload: job.id.clone(),
                    namespace: ns.clone(),
                    pod: format!("{}-{attempt}-{w}", job.id),
                    prefix: prefix.then(|| format!("[w{w}] ")),
                })
                .collect();
            let inner = logs::read(&st, sources, how).await;
            let over = attempt_over(st.clone(), job.id.clone(), attempt, how.follow);
            let mut inner = inner.take_until(Box::pin(over));
            while let Some(item) = inner.next().await {
                yield item;
            }
            if !in_turn {
                return;
            }
            sent = attempt;
            // `tail` and `since` are about what was written before the reader came. A later
            // attempt starts after that, so all of it is new.
            how.tail = None;
            how.since = None;
            match st.store.job_by_id(&job.id).await {
                Ok(Some(j)) => job = j,
                _ => return,
            }
        }
    };
    Ok(text_stream(Box::pin(stream)))
}

/// Resolves a moment after `attempt` of the job is over (so its last lines arrive): the job
/// has finished or moved on to a later attempt. Also when the server stops. Without `follow`,
/// never.
async fn attempt_over(state: AppState, id: String, attempt: u32, follow: bool) {
    if !follow {
        return std::future::pending().await;
    }
    let mut stop = state.shutdown_signal();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = AppState::stopping(&mut stop) => return,
        }
        match state.store.job_by_id(&id).await {
            Ok(Some(j)) if !j.state.is_terminal() && j.attempt <= attempt => {}
            _ => break,
        }
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
}

#[derive(Debug, Default, Deserialize)]
struct QueueQuery {
    pool: Option<String>,
}

async fn queue(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Query(q): Query<QueueQuery>,
) -> ApiResult<Json<Queue>> {
    let world = snapshot::world(&state).await?;
    let mut view = quark_sched::queue_view(&world.snap);
    let in_pool = |j: &Job| {
        q.pool
            .as_deref()
            .is_none_or(|p| j.spec.pool.as_deref().unwrap_or(quark_model::DEFAULT_POOL) == p)
    };
    view.running.retain(|j| in_pool(j));
    view.waiting.retain(|e| in_pool(&e.job));
    let base = state
        .config
        .base_url
        .as_str()
        .trim_end_matches('/')
        .to_string();
    let fix = |j: &mut Job| {
        j.url = Some(format!("{base}/jobs/{}", j.id));
        if !(auth.is_admin() || j.owner == auth.user.username) {
            views::redact(j);
        }
    };
    for j in view.running.iter_mut() {
        fix(j);
    }
    for e in view.waiting.iter_mut() {
        fix(&mut e.job);
    }
    Ok(Json(view))
}
