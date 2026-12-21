//! One registry per server. The registry owns transfer recovery and blob leases.
//! The host serializes destructive operations with the interval between resolving
//! a tag and committing its workload in the separate control-plane database.
mod api;
mod policy;
mod resolve;

use crate::{
    AppState,
    audit::Actor,
    ext::{Extensions, Module},
    seams::Seams,
};
use axum::{
    Router,
    extract::{Request, State},
    response::{IntoResponse, Response},
    routing::any,
};
use http::{Method, StatusCode};
use quark_model::{ApiError, AuditOutcome, GcReport};
use quark_registry::{Error, Registry};
pub(crate) use resolve::{architectures, candidates};
use std::sync::Arc;
use tokio::{
    sync::{Notify, OnceCell, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock},
    task::JoinHandle,
};
use tower::ServiceExt;

pub(crate) struct Images;

#[derive(Default)]
struct Storage {
    opened: OnceCell<(Registry, Router)>,
    pins: Arc<RwLock<()>>,
    writes: Arc<RwLock<()>>,
    collect: Notify,
}

impl Module for Images {
    fn name(&self) -> &'static str {
        "registry"
    }
    fn register(&self, seams: &Seams, extensions: &Extensions) {
        extensions.insert(Storage::default());
        seams.set_image_resolver(Arc::new(Images));
    }
    fn api(&self) -> Router<AppState> {
        api::routes()
    }
    fn root(&self) -> Router<AppState> {
        Router::new()
            .route("/v2", any(distribution))
            .route("/v2/", any(distribution))
            .route("/v2/{*path}", any(distribution))
    }
    fn start(&self, state: &AppState) -> Vec<JoinHandle<()>> {
        vec![tokio::spawn(maintenance(state.clone()))]
    }
}

fn storage(state: &AppState) -> Result<Arc<Storage>, ApiError> {
    state.extensions.get().ok_or_else(|| {
        ApiError::not_configured("This server has no registry.")
            .hint("Use an external image with a registry host.")
    })
}

fn failure(e: Error) -> ApiError {
    match e {
        Error::Rejected {
            status: StatusCode::NOT_FOUND,
            message,
            ..
        } => ApiError::new(quark_model::ErrorCode::NotFound, message),
        Error::Rejected {
            status: StatusCode::FORBIDDEN,
            message,
            ..
        } => ApiError::conflict(message),
        Error::Rejected { message, .. } => ApiError::invalid(message),
        e => {
            tracing::error!(error=%e,"registry operation failed");
            ApiError::unavailable("The image registry is unavailable.").hint(
                "Check free space, permissions and the registry database under QUARK_DATA_DIR.",
            )
        }
    }
}

impl Storage {
    // Module registration is synchronous. Startup and early requests share one
    // open attempt, and a failed open can be retried after repairing the volume.
    async fn open(&self, state: &AppState) -> quark_registry::Result<&(Registry, Router)> {
        self.opened
            .get_or_try_init(|| async {
                let host = Arc::new(policy::Host(Arc::downgrade(&state.0)));
                let reg = Registry::open(
                    state.config.data_dir.join("registry"),
                    Default::default(),
                    host.clone(),
                    host,
                )
                .await?;
                let router = reg.router();
                Ok((reg, router))
            })
            .await
    }
}

/// The bytes the registry stores, for Quark's own metrics. `None` when it cannot say right now.
pub(crate) async fn stored_bytes(state: &AppState) -> Option<u64> {
    let usage = registry(state).await.ok()?.usage().await;
    usage.ok().map(|u| u.stored_bytes)
}

async fn registry(state: &AppState) -> Result<Registry, ApiError> {
    Ok(storage(state)?
        .open(state)
        .await
        .map_err(failure)?
        .0
        .clone())
}

async fn distribution(State(state): State<AppState>, mut req: Request) -> Response {
    let store = match storage(&state) {
        Ok(s) => s,
        Err(_) => return Error::Unavailable.into_response(),
    };
    let router = match store.open(&state).await {
        Ok((_, r)) => r,
        Err(e) => return e.into_response(),
    };
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        // The registry completes disconnected transfers in a spawned task.
        // Keep the guard in the request so it travels with that task.
        req.extensions_mut()
            .insert(Arc::new(store.writes.clone().read_owned().await));
    }
    let delete = req.method() == Method::DELETE;
    let dispatch = router.clone().oneshot(req);
    let result = if delete {
        let _lock = store.pins.write().await;
        policy::with_pins(dispatch).await
    } else {
        dispatch.await
    };
    match result {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

/// Keep a newly resolved reference alive through the submission transaction.
pub(crate) async fn submitting(state: &AppState) -> Option<OwnedRwLockReadGuard<()>> {
    Some(
        state
            .extensions
            .get::<Storage>()?
            .pins
            .clone()
            .read_owned()
            .await,
    )
}

async fn changed(
    state: &AppState,
    actor: &Actor,
    action: &str,
    target: Option<&str>,
    summary: String,
) {
    state
        .audit(actor, action, target, AuditOutcome::Ok, summary)
        .await;
    state.hub.changed("images", target, None);
    state.hub.changed("registry", None, None);
}

async fn gc(state: &AppState, actor: &Actor) -> Result<GcReport, ApiError> {
    let store = storage(state)?;
    let _exclusive = store.pins.write().await;
    let reg = registry(state).await?;
    let result = policy::with_pins(reg.gc()).await.map_err(failure);
    match &result {
        Ok(report) => {
            changed(
                state,
                actor,
                "registry.gc",
                None,
                format!(
                    "Pruned {} tags and freed {} bytes.",
                    report.tags_removed, report.bytes_freed
                ),
            )
            .await
        }
        Err(e) => {
            state
                .audit(actor, "registry.gc", None, AuditOutcome::Error, &e.message)
                .await
        }
    }
    result
}

async fn maintenance(state: AppState) {
    let Ok(store) = storage(&state) else { return };
    let mut stop = state.shutdown_signal();
    if let Err(e) = store.open(&state).await {
        tracing::error!(error=%e,"cannot open the registry under QUARK_DATA_DIR");
    }
    loop {
        // Recompute after every run, including a deletion-triggered one.
        let seconds = (3 * 3600 - state.now().timestamp()).rem_euclid(86400);
        let wait =
            std::time::Duration::from_secs(if seconds == 0 { 86400 } else { seconds as u64 });
        tokio::select! {
            _=AppState::stopping(&mut stop)=>break,
            _=tokio::time::sleep(wait)=>{},
            _=store.collect.notified()=>{},
        }
        if let Err(e) = gc(&state, &Actor::system()).await {
            tracing::warn!(error=%e,"registry maintenance failed");
        }
    }
}

pub(crate) struct LockedOwner {
    registry: Registry,
    _writes: OwnedRwLockWriteGuard<()>,
    _pins: OwnedRwLockWriteGuard<()>,
}

/// Take these guards before opening the account transaction. A transfer may
/// need to write its audit record before releasing its guard.
pub(crate) async fn lock_owner(
    state: &AppState,
    owner: &str,
    force: bool,
) -> Result<Option<LockedOwner>, ApiError> {
    if !force || !state.has_module("registry") {
        return Ok(None);
    }
    let store = storage(state)?;
    let registry = registry(state).await?;
    let writes = store.writes.clone().try_write_owned().map_err(|_| {
        ApiError::conflict("A registry write is in progress. Retry the deletion after it finishes.")
    })?;
    let pins = store.pins.clone().write_owned().await;
    // Refuse before stopping any of the owner's own workloads.
    policy::check_dependents(state, owner)
        .await
        .map_err(failure)?;
    Ok(Some(LockedOwner {
        registry,
        _writes: writes,
        _pins: pins,
    }))
}

impl LockedOwner {
    pub(crate) async fn remove(&self, owner: &str) -> Result<(), ApiError> {
        policy::with_pins(self.registry.delete_owner(owner))
            .await
            .map_err(failure)?;
        Ok(())
    }
    pub(crate) async fn removed(self, state: &AppState, actor: &Actor, owner: &str) {
        drop(self);
        if let Ok(store) = storage(state) {
            store.collect.notify_one();
        }
        changed(
            state,
            actor,
            "image.delete_owner",
            Some(owner),
            format!("Removed the repositories and upload sessions of {owner}."),
        )
        .await;
    }
}
