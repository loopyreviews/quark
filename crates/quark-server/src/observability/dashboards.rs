//! Definition storage and manifest participation share validation and target resolution.
use super::runtime;
use crate::{
    AppState,
    auth::{Auth, Reader, Writer},
    error::{ApiResult, AppError, Body, Path},
    ext::{Extensions, Module},
    seams::{ApplyContext, ManifestPart, Seams},
};
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use chrono::{DateTime, Utc};
use quark_model::{
    ApiError, Applied, AuditOutcome, Dashboard, DashboardSpec, DashboardTarget, IdKind, Pipeline,
    Violation,
    ids::{is_id, new_id},
};
use quark_observe::{
    job_dashboard, personal_dashboard, pipeline_dashboard, platform_dashboard, service_dashboard,
    substitute,
};
use quark_store::{Tx, UserRow};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

pub(crate) struct Dashboards;
impl Module for Dashboards {
    fn name(&self) -> &'static str {
        "dashboards"
    }
    fn register(&self, seams: &Seams, _: &Extensions) {
        seams.register_manifest_part(Arc::new(Self));
    }
    fn api(&self) -> Router<AppState> {
        Router::new()
            .route("/dashboards", get(list).post(create))
            .route("/dashboards/{key}", get(one).put(update).delete(delete))
    }
}

pub(super) async fn resolve(
    s: &AppState,
    u: &UserRow,
    t: &mut DashboardTarget,
    cx: Option<&ApplyContext<'_>>,
) -> anyhow::Result<Result<(), Violation>> {
    if let Some(key) = &t.job {
        let id = if let Some(id) = cx.and_then(|c| c.jobs.get(key)) {
            Some(id.clone())
        } else {
            let j = if is_id(IdKind::Job, key) {
                s.store.job_by_id(key).await?
            } else {
                s.store.newest_job_named(&u.id, key).await?
            };
            j.filter(|j| j.user_id == u.id).map(|j| j.id)
        };
        if id.is_none() {
            return Ok(Err(Violation::new(
                "target.job",
                "unknown_job",
                "Choose an existing job in this account or manifest.",
            )));
        }
        t.job = id;
    }
    if let Some(key) = &t.service {
        let id = if let Some(id) = cx.and_then(|c| c.services.get(key)) {
            Some(id.clone())
        } else {
            let v = if is_id(IdKind::Service, key) {
                s.store.service_by_id(key).await?
            } else {
                s.store.service_by_name(&u.id, key).await?
            };
            v.filter(|v| v.user_id == u.id && v.deleted_at.is_none())
                .map(|v| v.id)
        };
        if id.is_none() {
            return Ok(Err(Violation::new(
                "target.service",
                "unknown_service",
                "Choose an existing service in this account or manifest.",
            )));
        }
        t.service = id;
    }
    if let Some(key) = &t.pipeline
        && cx.and_then(|c| c.pipeline) != Some(key.as_str())
        && !s
            .store
            .pipelines(Some(&u.id))
            .await?
            .iter()
            .any(|(_, p, _)| p == key)
    {
        return Ok(Err(Violation::new(
            "target.pipeline",
            "unknown_pipeline",
            "Choose an existing pipeline in this account or manifest.",
        )));
    }
    Ok(Ok(()))
}

async fn validate(
    s: &AppState,
    u: &UserRow,
    spec: &mut DashboardSpec,
    cx: Option<&ApplyContext<'_>>,
) -> anyhow::Result<Vec<Violation>> {
    let mut errors = spec.validate();
    if matches!(spec.name.as_str(), "platform" | "my-work")
        || [IdKind::Job, IdKind::Service, IdKind::Dashboard]
            .iter()
            .any(|k| is_id(*k, &spec.name))
    {
        errors.push(Violation::new(
            "name",
            "reserved_name",
            "Choose a dashboard name distinct from built-ins and ids.",
        ));
    }
    if let Err(v) = resolve(s, u, &mut spec.target, cx).await? {
        errors.push(v);
    } else {
        for (i, c) in spec.charts.iter().enumerate() {
            if let Err(e) = substitute(&spec.target, &c.query) {
                errors.push(Violation::new(
                    format!("charts[{i}].query"),
                    "missing_target",
                    e.to_string(),
                ))
            }
        }
    }
    Ok(errors)
}

pub(super) fn uid(u: &UserRow, id: &str) -> String {
    if id == "my-work" || id.starts_with("pipeline:") {
        let hash = Sha256::digest(format!("{}:{id}", u.id));
        format!("b-{}", hex::encode(&hash[..16]))
    } else {
        id.to_owned()
    }
}

fn links(s: &AppState, u: &UserRow, d: &mut Dashboard) {
    d.url = s.config.link(&format!("/dashboards/{}", d.id));
    if s.config.metrics.grafana_url.is_some() {
        d.embed_path = format!("/grafana/d/{}/{}?kiosk", uid(u, &d.id), d.spec.name);
    }
}

fn definition(
    s: &AppState,
    u: &UserRow,
    spec: DashboardSpec,
    at: DateTime<Utc>,
    builtin: Option<String>,
) -> Dashboard {
    let mut d = Dashboard {
        builtin: builtin.is_some(),
        owner: if builtin.is_some() {
            "platform".into()
        } else {
            u.username.clone()
        },
        id: builtin.unwrap_or_else(|| new_id(IdKind::Dashboard)),
        spec,
        url: String::new(),
        embed_path: String::new(),
        created_at: at,
        updated_at: at,
    };
    links(s, u, &mut d);
    d
}

pub(super) async fn inventory(
    s: &AppState,
    u: &UserRow,
    admin: bool,
) -> anyhow::Result<Vec<Dashboard>> {
    let mut out = s.store.dashboards(&u.id, None).await?;
    for d in &mut out {
        links(s, u, d);
    }
    out.push(definition(
        s,
        u,
        personal_dashboard(&u.username),
        u.created_at,
        Some("my-work".into()),
    ));
    if admin {
        out.push(definition(
            s,
            u,
            platform_dashboard(),
            DateTime::UNIX_EPOCH,
            Some("platform".into()),
        ));
    }
    let mut pipelines = BTreeMap::new();
    for row in s.store.dashboard_targets(&u.id).await? {
        let spec = if row.id.starts_with("j-") {
            job_dashboard(&row.id)
        } else {
            service_dashboard(&row.id)
        };
        out.push(definition(s, u, spec, row.created_at, Some(row.id)));
        if let Some(p) = row.pipeline {
            pipelines.insert(p, row.created_at);
        }
    }
    for (name, at) in pipelines {
        out.push(definition(
            s,
            u,
            pipeline_dashboard(&u.username, &name),
            at,
            Some(format!("pipeline:{name}")),
        ));
    }
    Ok(out)
}

async fn find(s: &AppState, a: &Auth, key: &str) -> ApiResult<Dashboard> {
    let u = &a.user;
    let missing = || ApiError::not_found(format!("dashboard {key}"));
    let (spec, at) = match key {
        "my-work" => (personal_dashboard(&u.username), u.created_at),
        "platform" if a.is_admin() => (platform_dashboard(), DateTime::UNIX_EPOCH),
        id if is_id(IdKind::Job, id) => {
            let j = s
                .store
                .job_by_id(id)
                .await?
                .filter(|j| j.user_id == u.id)
                .ok_or_else(missing)?;
            (job_dashboard(id), j.submitted_at)
        }
        id if is_id(IdKind::Service, id) => {
            let v = s
                .store
                .service_by_id(id)
                .await?
                .filter(|v| v.user_id == u.id && v.deleted_at.is_none())
                .ok_or_else(missing)?;
            (service_dashboard(id), v.created_at)
        }
        _ => {
            if let Some(p) = key.strip_prefix("pipeline:") {
                let (_, _, at) = s
                    .store
                    .pipelines(Some(&u.id))
                    .await?
                    .into_iter()
                    .find(|(_, name, _)| name == p)
                    .ok_or_else(missing)?;
                (pipeline_dashboard(&u.username, p), at)
            } else {
                let mut d = s.store.dashboard(&u.id, key).await?.ok_or_else(missing)?;
                links(s, u, &mut d);
                return Ok(d);
            }
        }
    };
    Ok(definition(s, u, spec, at, Some(key.to_owned())))
}

pub(super) async fn owns_uid(s: &AppState, a: &Auth, id: &str) -> ApiResult<bool> {
    if id.starts_with("b-") {
        return Ok(uid(&a.user, "my-work") == id
            || s.store
                .pipelines(Some(&a.user.id))
                .await?
                .iter()
                .any(|(_, p, _)| uid(&a.user, &format!("pipeline:{p}")) == id));
    }
    if ![IdKind::Job, IdKind::Service, IdKind::Dashboard]
        .iter()
        .any(|kind| is_id(*kind, id))
    {
        return Ok(false);
    }
    match find(s, a, id).await {
        Ok(d) => Ok(d.id == id),
        Err(e) if e.code() == quark_model::ErrorCode::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

async fn list(State(s): State<AppState>, Reader(a): Reader) -> ApiResult<Json<Vec<Dashboard>>> {
    Ok(Json(inventory(&s, &a.user, a.is_admin()).await?))
}
async fn one(
    State(s): State<AppState>,
    Reader(a): Reader,
    Path(key): Path<String>,
) -> ApiResult<Json<Dashboard>> {
    Ok(Json(find(&s, &a, &key).await?))
}
async fn changed(s: &AppState, a: &Auth, id: &str, action: &str) {
    s.audit(
        &a.actor(),
        action,
        Some(id),
        AuditOutcome::Ok,
        format!("Dashboard {id} changed."),
    )
    .await;
    s.hub.changed("dashboards", Some(id), Some(a.username()));
    if let Ok(r) = runtime(s) {
        r.wake.notify_one();
    }
}
fn policy(s: &AppState, u: &UserRow) -> Option<Violation> {
    (!s.policy_of(u).manage_dashboards).then(|| {
        Violation::new(
            "",
            "policy_dashboards_not_allowed",
            "This account cannot manage dashboards. Ask an admin to enable manage_dashboards.",
        )
    })
}

async fn require_management(s: &AppState, a: &Auth) -> ApiResult<()> {
    if let Some(v) = policy(s, &a.user) {
        s.audit(
            &a.actor(),
            "access.denied",
            Some("dashboards"),
            AuditOutcome::Denied,
            v.message.clone(),
        )
        .await;
        return Err(ApiError::policy(vec![v]).into());
    }
    Ok(())
}

async fn checked(s: &AppState, u: &UserRow, mut spec: DashboardSpec) -> ApiResult<DashboardSpec> {
    let errors = validate(s, u, &mut spec, None).await?;
    if !errors.is_empty() {
        return Err(ApiError::validation(errors).into());
    }
    Ok(spec)
}
async fn create(
    State(s): State<AppState>,
    Writer(a): Writer,
    Body(spec): Body<DashboardSpec>,
) -> ApiResult<(StatusCode, Json<Dashboard>)> {
    require_management(&s, &a).await?;
    let d = definition(
        &s,
        &a.user,
        checked(&s, &a.user, spec).await?,
        s.now(),
        None,
    );
    s.store.insert_dashboard(&a.user.id, &d, None).await?;
    changed(&s, &a, &d.id, "dashboard.create").await;
    Ok((StatusCode::CREATED, Json(d)))
}
async fn editable(s: &AppState, a: &Auth, key: &str) -> ApiResult<Dashboard> {
    require_management(s, a).await?;
    let d = find(s, a, key).await?;
    if d.builtin {
        return Err(ApiError::forbidden("Built-in dashboards are read-only.").into());
    }
    Ok(d)
}
async fn update(
    State(s): State<AppState>,
    Writer(a): Writer,
    Path(key): Path<String>,
    Body(spec): Body<DashboardSpec>,
) -> ApiResult<Json<Dashboard>> {
    let mut d = editable(&s, &a, &key).await?;
    d.spec = checked(&s, &a.user, spec).await?;
    d.updated_at = s.now();
    s.store
        .update_dashboard(&a.user.id, &d.id, &d.spec, d.updated_at)
        .await?;
    links(&s, &a.user, &mut d);
    changed(&s, &a, &d.id, "dashboard.update").await;
    Ok(Json(d))
}
async fn delete(
    State(s): State<AppState>,
    Writer(a): Writer,
    Path(key): Path<String>,
) -> ApiResult<StatusCode> {
    let d = editable(&s, &a, &key).await?;
    s.store.delete_dashboard(&a.user.id, &d.id).await?;
    changed(&s, &a, &d.id, "dashboard.delete").await;
    Ok(StatusCode::NO_CONTENT)
}

#[async_trait::async_trait]
impl ManifestPart for Dashboards {
    fn name(&self) -> &'static str {
        "dashboards"
    }
    async fn check(
        &self,
        s: &AppState,
        cx: &ApplyContext<'_>,
        plan: &mut quark_model::Plan,
    ) -> anyhow::Result<Vec<Violation>> {
        let existing = s.store.dashboards(&cx.owner.id, None).await?;
        let replacing = match cx.pipeline.filter(|_| cx.replace) {
            Some(p) => s.store.dashboards(&cx.owner.id, Some(p)).await?,
            None => Vec::new(),
        };
        let denied = policy(s, cx.owner);
        let mut errors = Vec::new();
        if let Some(v) = &denied {
            errors.push(v.clone().under("dashboards"));
        }
        let mut seen = HashSet::new();
        for (i, d) in cx.manifest.dashboards.iter().enumerate() {
            let field = format!("dashboards[{i}]");
            let replace = replacing.iter().any(|old| old.spec.name == d.name);
            plan.dashboards.push(quark_model::PlannedPage {
                name: d.name.clone(),
                action: if replace {
                    quark_model::PlanAction::Replace
                } else {
                    quark_model::PlanAction::Create
                },
                urls: None,
            });
            if denied.is_some() {
                continue;
            }
            if !replace && existing.iter().any(|old| old.spec.name == d.name) {
                errors.push(Violation::new(
                    format!("{field}.name"),
                    "name_taken",
                    format!("A dashboard named {} already exists.", d.name),
                ));
            }
            if !seen.insert(&d.name) {
                errors.push(Violation::new(
                    format!("{field}.name"),
                    "duplicate_name",
                    "Choose distinct dashboard names.",
                ));
            }
            errors.extend(
                validate(s, cx.owner, &mut d.clone(), Some(cx))
                    .await?
                    .into_iter()
                    .map(|v| v.under(&field)),
            );
        }
        Ok(errors)
    }
    async fn create(
        &self,
        s: &AppState,
        cx: &ApplyContext<'_>,
        tx: &mut Tx,
        applied: &mut Applied,
    ) -> Result<(), AppError> {
        for mut spec in cx.manifest.dashboards.clone() {
            resolve(s, cx.owner, &mut spec.target, Some(cx))
                .await?
                .map_err(|v| ApiError::validation(vec![v]))?;
            let d = definition(s, cx.owner, spec, cx.now, None);
            tx.insert_dashboard(&cx.owner.id, &d, cx.pipeline).await?;
            applied.dashboards.push(d);
        }
        Ok(())
    }
    async fn after_commit(&self, s: &AppState, applied: &Applied) {
        for d in &applied.dashboards {
            s.hub.changed("dashboards", Some(&d.id), Some(&d.owner));
        }
        if let Ok(r) = runtime(s) {
            r.wake.notify_one();
        }
    }
    async fn list(
        &self,
        s: &AppState,
        u: &UserRow,
        p: &str,
        into: &mut Pipeline,
    ) -> anyhow::Result<()> {
        for mut d in s.store.dashboards(&u.id, Some(p)).await? {
            links(s, u, &mut d);
            into.created_at = into.created_at.min(d.created_at);
            into.dashboards.push(d);
        }
        Ok(())
    }
    async fn remove(&self, _: &AppState, u: &UserRow, p: &str, tx: &mut Tx) -> anyhow::Result<()> {
        tx.delete_pipeline_dashboards(&u.id, p).await?;
        Ok(())
    }
}
