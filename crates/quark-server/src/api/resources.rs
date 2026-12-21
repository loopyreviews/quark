//! Secrets and volumes: always the caller's own. A secret's value is sealed with the master key
//! when it arrives and never returned; workloads get it as one Kubernetes secret each.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, put};
use quark_model::{
    Access, ApiError, AuditOutcome, Secret, SetSecret, Volume, ids, platform::SECRET_MAX_BYTES,
};
use quark_store::UserRow;

use crate::api::invalid_field;
use crate::auth::{Reader, Writer};
use crate::error::{ApiResult, AppError, Body, Path};
use crate::state::AppState;
use crate::work::SECRET_PURPOSE;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/secrets", get(list_secrets))
        .route("/secrets/{name}", put(set_secret).delete(delete_secret))
        .route("/volumes", get(list_volumes))
        .route("/volumes/{name}", delete(delete_volume))
}

/// What the owner runs that has not finished, with the secrets and volumes each uses.
struct InUse {
    secrets: Vec<(String, Vec<String>)>,
    volumes: Vec<(String, Vec<String>)>,
}

async fn in_use(state: &AppState, owner: &UserRow) -> Result<InUse, AppError> {
    let mut secrets = Vec::new();
    let mut volumes = Vec::new();
    for j in state.store.unfinished_jobs_of(&owner.id).await? {
        secrets.push((
            j.id.clone(),
            j.spec.secrets.iter().map(|s| s.name.clone()).collect(),
        ));
        volumes.push((
            j.id.clone(),
            j.spec.volumes.iter().map(|v| v.name.clone()).collect(),
        ));
    }
    for s in state.store.live_services_of(&owner.id).await? {
        let mut names: Vec<String> = s.spec.secrets.iter().map(|x| x.name.clone()).collect();
        if let Access::Password { secret } = &s.spec.expose.access {
            names.push(secret.clone());
        }
        secrets.push((s.id.clone(), names));
        volumes.push((
            s.id.clone(),
            s.spec.volumes.iter().map(|v| v.name.clone()).collect(),
        ));
    }
    Ok(InUse { secrets, volumes })
}

fn users_of(list: &[(String, Vec<String>)], name: &str) -> Vec<String> {
    list.iter()
        .filter(|(_, names)| names.iter().any(|n| n == name))
        .map(|(id, _)| id.clone())
        .collect()
}

async fn list_secrets(
    State(state): State<AppState>,
    Reader(auth): Reader,
) -> ApiResult<Json<Vec<Secret>>> {
    let used = in_use(&state, &auth.user).await?;
    let out = state
        .store
        .secrets_of(&auth.user.id)
        .await?
        .into_iter()
        .map(|s| Secret {
            used_by: users_of(&used.secrets, &s.name),
            name: s.name,
            owner: auth.user.username.clone(),
            created_at: s.created_at,
            updated_at: s.updated_at,
        })
        .collect();
    Ok(Json(out))
}

async fn set_secret(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(name): Path<String>,
    Body(req): Body<SetSecret>,
) -> ApiResult<Json<Secret>> {
    if let Err(e) = ids::validate_name("secret", &name) {
        return Err(invalid_field(
            "name",
            "invalid_name",
            crate::api::sentence(&e.to_string()),
        ));
    }
    if req.value.len() > SECRET_MAX_BYTES {
        return Err(invalid_field(
            "value",
            "too_large",
            format!("A secret can hold at most {} KiB.", SECRET_MAX_BYTES / 1024),
        ));
    }
    let now = state.now();
    let sealed = state.keys.seal(SECRET_PURPOSE, req.value.as_bytes());
    state
        .store
        .put_secret(&auth.user.id, &name, &sealed, now)
        .await?;
    state
        .audit(
            &auth.actor(),
            "secret.set",
            Some(&name),
            AuditOutcome::Ok,
            format!("Set the secret {name}."),
        )
        .await;
    state
        .hub
        .changed("secrets", Some(&name), Some(&auth.user.username));
    let used = in_use(&state, &auth.user).await?;
    let row = state
        .store
        .secrets_of(&auth.user.id)
        .await?
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| AppError::internal(anyhow::anyhow!("a secret vanished after it was set")))?;
    Ok(Json(Secret {
        used_by: users_of(&used.secrets, &name),
        name: row.name,
        owner: auth.user.username.clone(),
        created_at: row.created_at,
        updated_at: row.updated_at,
    }))
}

async fn delete_secret(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    let used = users_of(&in_use(&state, &auth.user).await?.secrets, &name);
    if !used.is_empty() {
        return Err(ApiError::conflict(format!(
            "The secret {name} is used by unfinished work: {}.",
            used.join(", ")
        ))
        .hint("Wait for it to finish, or cancel or delete it, then delete the secret.")
        .into());
    }
    if !state.store.delete_secret(&auth.user.id, &name).await? {
        return Err(ApiError::not_found(format!("secret {name}")).into());
    }
    state
        .audit(
            &auth.actor(),
            "secret.delete",
            Some(&name),
            AuditOutcome::Ok,
            format!("Deleted the secret {name}."),
        )
        .await;
    state
        .hub
        .changed("secrets", Some(&name), Some(&auth.user.username));
    Ok(StatusCode::NO_CONTENT)
}

async fn list_volumes(
    State(state): State<AppState>,
    Reader(auth): Reader,
) -> ApiResult<Json<Vec<Volume>>> {
    let used = in_use(&state, &auth.user).await?;
    let out = state
        .store
        .volumes(Some(&auth.user.id))
        .await?
        .into_iter()
        .map(|v| Volume {
            used_by: users_of(&used.volumes, &v.name),
            name: v.name,
            owner: v.owner,
            size: v.size,
            node: v.node,
            created_at: v.created_at,
        })
        .collect();
    Ok(Json(out))
}

async fn delete_volume(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    let used = users_of(&in_use(&state, &auth.user).await?.volumes, &name);
    if !used.is_empty() {
        return Err(ApiError::conflict(format!(
            "The volume {name} is mounted by unfinished work: {}.",
            used.join(", ")
        ))
        .hint("Wait for it to finish, or cancel or delete it, then delete the volume.")
        .into());
    }
    let volume = state
        .store
        .volume(&auth.user.id, &name)
        .await?
        .ok_or_else(|| AppError::from(ApiError::not_found(format!("volume {name}"))))?;
    if !state.store.delete_volume(&auth.user.id, &name).await? {
        return Err(ApiError::not_found(format!("volume {name}")).into());
    }
    let (cluster, ns, claim) = (
        state.cluster.clone(),
        ids::user_namespace(&auth.user.username),
        volume.id.clone(),
    );
    tokio::spawn(async move {
        match cluster.delete_volume(&ns, &claim).await {
            Ok(()) | Err(quark_kube::ClusterError::NotFound(_)) => {}
            Err(e) => {
                tracing::warn!(volume = %claim, error = %e, "cannot delete a volume's claim; delete it by hand")
            }
        }
    });
    state
        .audit(
            &auth.actor(),
            "volume.delete",
            Some(&name),
            AuditOutcome::Ok,
            format!("Deleted the volume {name} and its data."),
        )
        .await;
    state
        .hub
        .changed("volumes", Some(&name), Some(&auth.user.username));
    Ok(StatusCode::NO_CONTENT)
}
