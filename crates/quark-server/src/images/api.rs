//! JSON management endpoints. OCI authentication is separate from API scopes.
use super::{changed, failure, policy::with_pins, registry, storage};
use crate::{
    AppState,
    api::page_limit,
    auth::{Admin, Auth, Reader, Writer},
    error::{ApiResult, Body, Path, Query},
};
use axum::{
    Json, Router,
    extract::State,
    routing::{delete, get, post, put},
};
use http::StatusCode;
use quark_model::{ApiError, GcReport, ImageTag, Page, RegistryUsage, Repository, Retention, Role};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/images", get(list))
        .route("/images/{owner}/{name}", get(repository).delete(remove))
        .route("/images/{owner}/{name}/tags", get(tags))
        .route("/images/{owner}/{name}/tags/{tag}", delete(untag))
        .route("/images/{owner}/{name}/retention", put(retention))
        .route("/registry", get(usage))
        .route("/registry/gc", post(collect))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    user: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

async fn list(
    State(state): State<AppState>,
    _: Reader,
    Query(q): Query<List>,
) -> ApiResult<Json<Page<Repository>>> {
    let limit = page_limit(q.limit)?;
    Ok(Json(
        registry(&state)
            .await?
            .repositories(q.user.as_deref(), limit, q.cursor.as_deref())
            .await
            .map_err(failure)?,
    ))
}

type Repo = Path<(String, String)>;

async fn repository(
    State(state): State<AppState>,
    _: Reader,
    Path((owner, name)): Repo,
) -> ApiResult<Json<Repository>> {
    Ok(Json(
        registry(&state)
            .await?
            .repository(&format!("{owner}/{name}"))
            .await
            .map_err(failure)?,
    ))
}

async fn tags(
    State(state): State<AppState>,
    _: Reader,
    Path((owner, name)): Repo,
) -> ApiResult<Json<Vec<ImageTag>>> {
    let reg = registry(&state).await?;
    Ok(Json(
        with_pins(&state, reg.tags(&format!("{owner}/{name}")))
            .await
            .map_err(failure)?,
    ))
}

fn writable(auth: &Auth, owner: &str, name: &str) -> Result<String, ApiError> {
    if !auth.is_admin() && (auth.username() != owner || auth.user.role == Role::Viewer) {
        return Err(ApiError::forbidden(
            "Only the repository owner with write access or an administrator can change images.",
        ));
    }
    Ok(format!("{owner}/{name}"))
}

async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path((owner, name)): Repo,
) -> ApiResult<StatusCode> {
    delete_image(state, auth, owner, name, None).await
}

async fn untag(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path((owner, name, tag)): Path<(String, String, String)>,
) -> ApiResult<StatusCode> {
    delete_image(state, auth, owner, name, Some(tag)).await
}

async fn delete_image(
    state: AppState,
    auth: Auth,
    owner: String,
    name: String,
    tag: Option<String>,
) -> ApiResult<StatusCode> {
    let repo = writable(&auth, &owner, &name)?;
    let store = storage(&state)?;
    let reg = registry(&state).await?;
    let lock = store.pins.write().await;
    let target = if let Some(tag) = tag {
        with_pins(&state, reg.delete_tag(&repo, &tag))
            .await
            .map_err(failure)?;
        format!("{repo}:{tag}")
    } else {
        with_pins(&state, reg.delete_repository(&repo))
            .await
            .map_err(failure)?;
        repo.clone()
    };
    drop(lock);
    store.collect.notify_one();
    changed(
        &state,
        &auth.actor(),
        "image.delete",
        Some(&repo),
        format!("Deleted {target}."),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn retention(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path((owner, name)): Repo,
    Body(rule): Body<Option<Retention>>,
) -> ApiResult<Json<Repository>> {
    let repo = writable(&auth, &owner, &name)?;
    let result = registry(&state)
        .await?
        .set_retention(&repo, rule)
        .await
        .map_err(failure)?;
    changed(
        &state,
        &auth.actor(),
        "image.retention",
        Some(&repo),
        format!("Updated retention for {repo}."),
    )
    .await;
    Ok(Json(result))
}

async fn usage(State(state): State<AppState>, _: Reader) -> ApiResult<Json<RegistryUsage>> {
    let mut usage = registry(&state).await?.usage().await.map_err(failure)?;
    let path = state.config.data_dir.clone();
    let stats = tokio::task::spawn_blocking(move || rustix::fs::statvfs(path))
        .await
        .map_err(|_| failure(quark_registry::Error::Unavailable))?
        .map_err(|e| failure(quark_registry::Error::Storage(e.into())))?;
    usage.free_bytes = Some(stats.f_bavail.saturating_mul(stats.f_frsize));
    Ok(Json(usage))
}

async fn collect(State(state): State<AppState>, Admin(auth): Admin) -> ApiResult<Json<GcReport>> {
    Ok(Json(super::gc(&state, &auth.actor()).await?))
}
