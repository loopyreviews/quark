//! Controls: small pages of buttons for chosen jobs and services, served by the gateway.
//!
//! A control's targets are checked when it is created: each must be a job or service its owner
//! may act on, named by id or by name. What its buttons may do is fixed then too. Its hostnames
//! come from the same planner as a service's, so a control is private, public under an
//! integration's domain, or both, and can never take Quark's own address. A control with a
//! `ttl` is removed when it runs out. Controls can also be part of a manifest.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use quark_model::{
    Access, ApiError, Applied, AuditOutcome, Control, ControlSpec, IdKind, Pipeline, Violation, ids,
};
use quark_store::{ControlRow, NewControl, RouteRow, StoreError, Tx, UserRow};
use serde::Deserialize;

use super::table::CONTROL;
use super::{CONTROLS_TOPIC, announce};
use crate::audit::Actor;
use crate::auth::{Auth, Reader, Writer};
use crate::error::{ApiResult, AppError, Body, Path, Query};
use crate::seams::{ApplyContext, ManifestPart};
use crate::state::AppState;
use crate::work::exposure::{self as routes_of, insert_routes, plan_routes_for};

/// How often expired controls are looked for.
const EXPIRY_EVERY: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------------------------
// Checking a spec
// ---------------------------------------------------------------------------------------------

/// A control's targets, resolved to ids, and what was wrong with them.
struct Resolved {
    jobs: Vec<String>,
    services: Vec<String>,
    problems: Vec<Violation>,
}

/// Resolves the targets of `spec` for `owner`. Names in a manifest resolve through `jobs` and
/// `services` first. Each must be a job or a live service `owner` may act on: their own, or
/// anyone's for an admin.
async fn resolve(
    state: &AppState,
    owner: &UserRow,
    spec: &ControlSpec,
    jobs: &BTreeMap<String, String>,
    services: &BTreeMap<String, String>,
) -> Result<Resolved, AppError> {
    let admin = owner.role == quark_model::Role::Admin;
    let mut out = Resolved {
        jobs: Vec::new(),
        services: Vec::new(),
        problems: Vec::new(),
    };
    for (i, j) in spec.jobs.iter().enumerate() {
        if let Some(id) = jobs.get(j) {
            out.jobs.push(id.clone());
            continue;
        }
        let row = if ids::is_id(IdKind::Job, j) {
            state.store.job_by_id(j).await?
        } else {
            state.store.newest_job_named(&owner.id, j).await?
        };
        match row {
            Some(r) if r.user_id == owner.id || admin => out.jobs.push(r.id),
            _ => out.problems.push(Violation::new(
                format!("jobs[{i}]"),
                "target_not_found",
                format!("There is no job {j} that this account may act on."),
            )),
        }
    }
    for (i, s) in spec.services.iter().enumerate() {
        if let Some(id) = services.get(s) {
            out.services.push(id.clone());
            continue;
        }
        let row = if ids::is_id(IdKind::Service, s) {
            state.store.service_by_id(s).await?
        } else {
            state.store.service_by_name(&owner.id, s).await?
        };
        match row.filter(|r| r.deleted_at.is_none()) {
            Some(r) if r.user_id == owner.id || admin => out.services.push(r.id),
            _ => out.problems.push(Violation::new(
                format!("services[{i}]"),
                "target_not_found",
                format!("There is no service {s} that this account may act on."),
            )),
        }
    }
    out.jobs.dedup();
    out.services.dedup();
    if let Access::Password { secret } = &spec.expose.access
        && state
            .store
            .sealed_secret(&owner.id, secret)
            .await?
            .is_none()
    {
        out.problems.push(Violation::new(
            "expose.access.secret",
            "secret_not_found",
            format!("There is no secret {secret} to take the password from. Create it first with quark secret set {secret}."),
        ));
    }
    if spec.expose.public && !state.policy_of(owner).public_services {
        out.problems.push(Violation::new(
            "expose.public",
            "policy_public_services",
            "This account may not publish on public hostnames.",
        ));
    }
    Ok(out)
}

/// The control's hostnames, with planner refusals turned into violations under `prefix`.
async fn plan(
    state: &AppState,
    owner: &UserRow,
    spec: &ControlSpec,
    id: &str,
) -> Result<Vec<RouteRow>, AppError> {
    plan_routes_for(
        state,
        owner,
        CONTROL,
        &spec.name,
        &spec.expose,
        id,
        &Default::default(),
    )
    .await
}

fn as_violations(e: &AppError, prefix: &str) -> Vec<Violation> {
    let api = e.api();
    if api.violations.is_empty() {
        vec![Violation::new("expose", "cannot_publish", api.message.clone()).under(prefix)]
    } else {
        api.violations
            .iter()
            .cloned()
            .map(|v| v.under(prefix))
            .collect()
    }
}

fn refuse(problems: Vec<Violation>) -> AppError {
    let (policy, other): (Vec<_>, Vec<_>) = problems
        .into_iter()
        .partition(|v| v.code.starts_with("policy_"));
    if !policy.is_empty() {
        ApiError::policy(policy).into()
    } else {
        ApiError::validation(other).into()
    }
}

fn expiry(
    spec: &ControlSpec,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    spec.ttl.map(|t| {
        now + chrono::Duration::seconds(i64::try_from(t.secs()).unwrap_or(i64::MAX / 1000))
    })
}

// ---------------------------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------------------------

async fn view(state: &AppState, row: &ControlRow) -> Result<Control, AppError> {
    Ok(Control {
        id: row.id.clone(),
        owner: row.owner.clone(),
        owner_avatar_url: row
            .owner_avatar
            .as_deref()
            .map(|v| quark_model::avatar_url(&row.owner, v)),
        spec: row.spec.clone(),
        urls: routes_of::urls_of(state, &row.id)
            .await
            .map_err(AppError::internal)?,
        expires_at: row.expires_at,
        created_at: row.created_at,
    })
}

/// The control a path segment names: an id, or the caller's control of that name. Someone
/// else's is not found, unless the caller is an admin.
async fn load(state: &AppState, auth: &Auth, segment: &str) -> Result<ControlRow, AppError> {
    let row = if ids::is_id(IdKind::Control, segment) {
        state.store.control(segment).await?
    } else {
        state.store.control_by_name(&auth.user.id, segment).await?
    };
    row.filter(|c| auth.is_admin() || c.user_id == auth.user.id)
        .ok_or_else(|| ApiError::not_found(format!("control {segment}")).into())
}

async fn changed(state: &AppState, owner: &str) {
    announce(state, CONTROLS_TOPIC, Some(owner));
    crate::work::exposure::changed(state);
    // Take effect at once rather than at the next rebuild.
    if let Err(e) = super::table::refresh(state).await {
        tracing::warn!(error = %e, "cannot rebuild the gateway's routes");
    }
}

// ---------------------------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------------------------

/// The routes under `/api/v1`.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/controls", get(list).post(create))
        .route("/controls/{control}", get(get_one).delete(remove))
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    /// Everyone's, for an admin.
    #[serde(default)]
    all: bool,
}

async fn list(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Vec<Control>>> {
    let rows = if q.all && auth.is_admin() {
        state.store.controls(None).await?
    } else {
        state.store.controls(Some(&auth.user.id)).await?
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        out.push(view(&state, r).await?);
    }
    Ok(Json(out))
}

async fn get_one(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(segment): Path<String>,
) -> ApiResult<Json<Control>> {
    let row = load(&state, &auth, &segment).await?;
    Ok(Json(view(&state, &row).await?))
}

async fn create(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Body(spec): Body<ControlSpec>,
) -> ApiResult<(StatusCode, Json<Control>)> {
    let mut problems = spec.validate();
    let none = BTreeMap::new();
    let resolved = resolve(&state, &auth.user, &spec, &none, &none).await?;
    problems.extend(resolved.problems);
    if state
        .store
        .control_by_name(&auth.user.id, &spec.name)
        .await?
        .is_some()
    {
        problems.push(name_taken(&spec.name));
    }
    if !problems.is_empty() {
        return Err(refuse(problems));
    }
    let mut spec = spec;
    spec.jobs = resolved.jobs;
    spec.services = resolved.services;
    let id = ids::new_id(IdKind::Control);
    let routes = plan(&state, &auth.user, &spec, &id).await?;
    let now = state.now();
    let mut tx = state.store.begin().await?;
    insert(&mut tx, &auth.user, &id, &spec, None, now).await?;
    insert_routes(&mut tx, &routes).await?;
    tx.commit().await?;
    changed(&state, &auth.user.username).await;
    let row = state.store.control(&id).await?.ok_or_else(|| {
        AppError::internal(anyhow::anyhow!("a control vanished after it was made"))
    })?;
    state
        .audit(
            &auth.actor(),
            "control.create",
            Some(&id),
            AuditOutcome::Ok,
            format!(
                "Created the control {} for {} jobs and {} services.",
                spec.name,
                spec.jobs.len(),
                spec.services.len()
            ),
        )
        .await;
    Ok((StatusCode::CREATED, Json(view(&state, &row).await?)))
}

fn name_taken(name: &str) -> Violation {
    Violation::new(
        "name",
        "name_taken",
        format!(
            "There is already a control named {name}. Choose another name, or delete that one first."
        ),
    )
}

async fn insert(
    tx: &mut Tx,
    owner: &UserRow,
    id: &str,
    spec: &ControlSpec,
    pipeline: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), AppError> {
    let new = NewControl {
        id: id.to_string(),
        user_id: owner.id.clone(),
        spec: spec.clone(),
        pipeline: pipeline.map(str::to_string),
        expires_at: expiry(spec, now),
        created_at: now,
    };
    match tx.insert_control(&new).await {
        Ok(()) => Ok(()),
        Err(StoreError::Conflict { .. }) => {
            Err(ApiError::validation(vec![name_taken(&spec.name)]).into())
        }
        Err(e) => Err(e.into()),
    }
}

async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(segment): Path<String>,
) -> ApiResult<StatusCode> {
    let row = load(&state, &auth, &segment).await?;
    state.store.delete_control(&row.id).await?;
    changed(&state, &row.owner).await;
    state
        .audit(
            &auth.actor(),
            "control.delete",
            Some(&row.id),
            AuditOutcome::Ok,
            format!("Deleted the control {}.", row.spec.name),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------------
// Expiry
// ---------------------------------------------------------------------------------------------

/// Removes controls whose `ttl` ran out.
pub async fn expire(state: &AppState) -> anyhow::Result<usize> {
    let expired = state.store.expired_controls(state.now()).await?;
    for c in &expired {
        if state.store.delete_control(&c.id).await? {
            state
                .audit(
                    &Actor::system(),
                    "control.expire",
                    Some(&c.id),
                    AuditOutcome::Ok,
                    format!(
                        "Removed the control {} of {}, whose time ran out.",
                        c.spec.name, c.owner
                    ),
                )
                .await;
            changed(state, &c.owner).await;
        }
    }
    Ok(expired.len())
}

/// Removes expired controls until the server stops.
pub async fn run_expiry(state: AppState) {
    let mut stop = state.shutdown_signal();
    let mut tick = tokio::time::interval(EXPIRY_EVERY);
    loop {
        tokio::select! {
            _ = AppState::stopping(&mut stop) => return,
            _ = tick.tick() => {}
        }
        if let Err(e) = expire(&state).await {
            tracing::warn!(error = %e, "cannot remove expired controls");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The manifest part
// ---------------------------------------------------------------------------------------------

/// The `controls` part of a manifest.
pub struct ControlsPart;

impl ControlsPart {
    /// The id a control of this apply gets: the same as the one it replaces in the same
    /// pipeline, so its hostname carries over, or a new one.
    async fn id_for(
        state: &AppState,
        cx: &ApplyContext<'_>,
        name: &str,
    ) -> anyhow::Result<(String, Option<quark_model::PlanAction>)> {
        match state.store.control_by_name(&cx.owner.id, name).await? {
            Some(c) if cx.pipeline.is_some() && c.pipeline.as_deref() == cx.pipeline => {
                Ok((c.id, cx.replace.then_some(quark_model::PlanAction::Replace)))
            }
            Some(c) => Ok((c.id, None)),
            None => Ok((
                ids::new_id(IdKind::Control),
                Some(quark_model::PlanAction::Create),
            )),
        }
    }
}

#[async_trait]
impl ManifestPart for ControlsPart {
    fn name(&self) -> &'static str {
        "controls"
    }

    async fn check(
        &self,
        state: &AppState,
        cx: &ApplyContext<'_>,
        preview: &mut quark_model::Plan,
    ) -> anyhow::Result<Vec<Violation>> {
        let mut out = Vec::new();
        let mut names = std::collections::HashSet::new();
        for (i, spec) in cx.manifest.controls.iter().enumerate() {
            let prefix = format!("controls[{i}]");
            out.extend(spec.validate().into_iter().map(|v| v.under(&prefix)));
            if !names.insert(spec.name.clone()) {
                out.push(
                    Violation::new(
                        "name",
                        "duplicate_name",
                        format!("The manifest has two controls named {}.", spec.name),
                    )
                    .under(&prefix),
                );
            }
            let resolved = resolve(state, cx.owner, spec, cx.jobs, cx.services)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.api().message))?;
            if let Access::Password { secret } = &spec.expose.access
                && resolved
                    .problems
                    .iter()
                    .any(|v| v.code == "secret_not_found")
            {
                preview.missing_secrets.push(secret.clone());
            }
            out.extend(resolved.problems.into_iter().map(|v| v.under(&prefix)));
            let (id, action) = Self::id_for(state, cx, &spec.name).await?;
            let mut urls = Vec::new();
            if action.is_none() {
                out.push(name_taken(&spec.name).under(&prefix));
            } else {
                match plan(state, cx.owner, spec, &id).await {
                    Ok(routes) => urls = routes_of::route_urls(state, &routes, cx.ports),
                    Err(e) => out.extend(as_violations(&e, &prefix)),
                }
            }
            preview.controls.push(quark_model::PlannedPage {
                name: spec.name.clone(),
                action: action.unwrap_or(quark_model::PlanAction::Create),
                urls: Some(urls),
            });
        }
        Ok(out)
    }

    async fn create(
        &self,
        state: &AppState,
        cx: &ApplyContext<'_>,
        tx: &mut Tx,
        applied: &mut Applied,
    ) -> Result<(), AppError> {
        for spec in &cx.manifest.controls {
            let resolved = resolve(state, cx.owner, spec, cx.jobs, cx.services).await?;
            if !resolved.problems.is_empty() {
                return Err(refuse(resolved.problems));
            }
            let mut spec = spec.clone();
            spec.jobs = resolved.jobs;
            spec.services = resolved.services;
            let (id, _) = Self::id_for(state, cx, &spec.name)
                .await
                .map_err(AppError::internal)?;
            let mut routes = plan(state, cx.owner, &spec, &id).await?;
            for route in &mut routes {
                route.created_at = cx.now;
            }
            insert(tx, cx.owner, &id, &spec, cx.pipeline, cx.now).await?;
            insert_routes(tx, &routes).await?;
            // In port mode the routes get their ports in this transaction, so the answer can
            // already say where the page is.
            let ports: HashMap<String, u16> = match super::ports::range(state) {
                Some(r) => {
                    tx.assign_gateway_ports(r.first, r.last, cx.now).await?;
                    tx.gateway_ports()
                        .await?
                        .into_iter()
                        .map(|(p, h)| (h, p))
                        .collect()
                }
                None => HashMap::new(),
            };
            let urls = routes_of::route_urls(state, &routes, &ports);
            applied.controls.push(Control {
                id,
                owner: cx.owner.username.clone(),
                owner_avatar_url: cx.owner.avatar_url(),
                urls,
                expires_at: expiry(&spec, cx.now),
                created_at: cx.now,
                spec,
            });
        }
        Ok(())
    }

    async fn after_commit(&self, state: &AppState, applied: &Applied) {
        if let Some(c) = applied.controls.first() {
            changed(state, &c.owner).await;
        }
    }

    async fn list(
        &self,
        state: &AppState,
        owner: &UserRow,
        pipeline: &str,
        into: &mut Pipeline,
    ) -> anyhow::Result<()> {
        for c in state.store.pipeline_controls(&owner.id, pipeline).await? {
            into.controls.push(
                view(state, &c)
                    .await
                    .map_err(|e| anyhow::anyhow!("{}", e.api().message))?,
            );
        }
        Ok(())
    }

    async fn remove(
        &self,
        state: &AppState,
        owner: &UserRow,
        pipeline: &str,
        tx: &mut Tx,
    ) -> anyhow::Result<()> {
        for c in state.store.pipeline_controls(&owner.id, pipeline).await? {
            tx.delete_control(&c.id).await?;
        }
        announce(state, CONTROLS_TOPIC, Some(&owner.username));
        Ok(())
    }
}
