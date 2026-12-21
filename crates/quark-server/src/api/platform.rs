//! Platform routes: server info, settings, the audit log, the event stream, and the probes.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::HeaderName;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use quark_model::{
    ApiError, AuditEvent, AuditOutcome, Change, Features, GatewayInfo, Page, RegistryInfo,
    ServerInfo, Settings,
};
use quark_store::AuditFilter;
use serde::Deserialize;
use tokio::sync::broadcast::error::RecvError;

use crate::api::{bad_cursor, invalid_field, page_limit};
use crate::auth::{Admin, Auth, Reader};
use crate::error::{ApiResult, Body, Query};
use crate::state::AppState;

/// How often an event stream sends a comment line to keep proxies from closing it.
pub const KEEPALIVE: Duration = Duration::from_secs(20);
/// On a response that is read as it is written (the event stream, a followed log): tells nginx,
/// and the ingress controllers built on it, to pass each piece on instead of collecting them.
pub const UNBUFFERED: (HeaderName, &str) = (HeaderName::from_static("x-accel-buffering"), "no");
/// How often an event stream checks that its credential still works.
const RECHECK: Duration = Duration::from_secs(30);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/info", get(info))
        .route("/settings", get(get_settings).put(put_settings))
        .route("/audit", get(audit))
        .route("/events", get(events))
}

/// `/healthz` and `/readyz`, outside `/api/v1`.
pub fn probes() -> Router<AppState> {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
}

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz(State(state): State<AppState>) -> Response {
    if state.is_shutting_down() {
        return crate::error::AppError::from(ApiError::unavailable("The server is shutting down."))
            .into_response();
    }
    let limit = Duration::from_secs(3);
    match tokio::time::timeout(limit, state.store.ping()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "readiness: the database does not answer");
            return crate::error::AppError::from(ApiError::unavailable(
                "The database does not answer.",
            ))
            .into_response();
        }
        Err(_) => {
            return crate::error::AppError::from(ApiError::unavailable(
                "The database did not answer within 3 seconds.",
            ))
            .into_response();
        }
    }
    match tokio::time::timeout(limit, state.cluster.health()).await {
        Ok(Ok(_)) => "ok".into_response(),
        Ok(Err(e)) => crate::error::AppError::from(ApiError::unavailable(format!(
            "The cluster does not answer: {e}"
        )))
        .into_response(),
        Err(_) => crate::error::AppError::from(ApiError::unavailable(
            "The cluster did not answer within 3 seconds.",
        ))
        .into_response(),
    }
}

async fn info(
    State(state): State<AppState>,
    mut parts: axum::http::request::Parts,
) -> ApiResult<Json<ServerInfo>> {
    let c = &state.config;
    let setup_required = state.store.count_active_admins().await? == 0;
    // Features are what really works now: native jobs where a node offers the runtime, public
    // services where an integration is ready. The domains are the caller's when signed in.
    let native_runtime = c.native_runtime_class.is_some()
        && state
            .store
            .nodes()
            .await?
            .iter()
            .any(|n| n.gone_at.is_none() && n.runtimes.contains(&quark_model::Runtime::Native));
    let caller = match crate::auth::authenticate(&mut parts, &state).await {
        Ok(auth) => Some(auth.user),
        Err(_) => None,
    };
    let public_domains = match &caller {
        Some(user) => state
            .seams
            .integrations()
            .domains_for(&state, user)
            .await?
            .into_iter()
            .map(|d| d.domain)
            .collect(),
        None => Vec::new(),
    };
    let public_services = !public_domains.is_empty();
    // Where images go and how services are reached describe the inside of an installation, and
    // this route answers anyone who can reach the server. Only a signed-in caller reads them.
    let (registry, private_url) = match &caller {
        Some(_) => (
            RegistryInfo {
                architectures: crate::images::architectures(&state, caller.as_ref()).await?,
                push_host: c.registry.push_host.clone(),
                pull_host: c.registry.pull_host.clone(),
                insecure: c.registry.insecure,
            },
            // Only an address something answers on: none while the gateway is off.
            c.gateway
                .private_url
                .clone()
                .filter(|_| state.has_module("gateway"))
                .unwrap_or_default(),
        ),
        None => (
            RegistryInfo {
                architectures: Vec::new(),
                push_host: String::new(),
                pull_host: String::new(),
                insecure: false,
            },
            String::new(),
        ),
    };
    Ok(Json(ServerInfo {
        name: "quark".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        setup_required,
        base_url: c.base_url.as_str().trim_end_matches('/').into(),
        registry,
        gateway: GatewayInfo {
            private_url,
            ports: c
                .gateway
                .ports
                .filter(|_| caller.is_some() && state.has_module("gateway"))
                .map(|r| r.to_string()),
            public_domains,
        },
        // Configured is not enough: the module that serves the feature must be mounted too.
        features: Features {
            registry: state.has_module("registry"),
            metrics: crate::observability::prometheus_ready(&state),
            grafana: crate::observability::grafana_ready(&state),
            public_services,
            native_runtime,
            email: state.mail.is_on(),
        },
    }))
}

async fn get_settings(State(state): State<AppState>, _: Reader) -> Json<Settings> {
    Json((*state.settings()).clone())
}

async fn put_settings(
    State(state): State<AppState>,
    Admin(auth): Admin,
    Body(settings): Body<Settings>,
) -> ApiResult<Json<Settings>> {
    if let Err(message) = settings.validate() {
        state
            .audit(
                &auth.actor(),
                "settings.update",
                Some("settings"),
                AuditOutcome::Denied,
                format!("Refused new settings: {message}"),
            )
            .await;
        return Err(invalid_field("", "invalid_settings", message));
    }
    state.store.put_settings(&settings, state.now()).await?;
    state.set_settings(settings.clone());
    state.hub.changed("settings", None, None);
    state
        .audit(
            &auth.actor(),
            "settings.update",
            Some("settings"),
            AuditOutcome::Ok,
            format!("{} replaced the platform settings.", auth.username()),
        )
        .await;
    Ok(Json(settings))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditQuery {
    actor: Option<String>,
    action: Option<String>,
    target: Option<String>,
    since: Option<String>,
    until: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

fn time_param(name: &str, v: Option<&str>) -> ApiResult<Option<DateTime<Utc>>> {
    v.map(|s| {
        DateTime::parse_from_rfc3339(s)
            .map(|t| t.with_timezone(&Utc))
            .map_err(|_| {
                ApiError::invalid(format!(
                    "{name} must be a time in RFC 3339, like 2026-12-20T09:00:00Z."
                ))
                .into()
            })
    })
    .transpose()
}

async fn audit(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Json<Page<AuditEvent>>> {
    let limit = page_limit(q.limit)?;
    let actor = if auth.is_admin() {
        q.actor
    } else {
        match q.actor {
            Some(a) if a != auth.username() => {
                return Err(
                    ApiError::forbidden("Members can only see their own actions.")
                        .hint("Leave out actor, or ask an admin.")
                        .into(),
                );
            }
            _ => Some(auth.username().to_string()),
        }
    };
    let before = q
        .cursor
        .as_deref()
        .map(|c| c.parse::<i64>().map_err(|_| bad_cursor()))
        .transpose()?;
    let items = state
        .store
        .list_audit(&AuditFilter {
            actor,
            action: q.action,
            target: q.target,
            since: time_param("since", q.since.as_deref())?,
            until: time_param("until", q.until.as_deref())?,
            before,
            limit,
        })
        .await?;
    let next_cursor = (items.len() == limit as usize)
        .then(|| items.last().map(|e| e.id.to_string()))
        .flatten();
    Ok(Json(Page { items, next_cursor }))
}

/// Whether a change is for this listener: admins hear everything, others their own things and
/// platform topics.
fn visible(auth: &Auth, change: &Change) -> bool {
    auth.is_admin()
        || match &change.owner {
            None => true,
            Some(owner) => owner == auth.username(),
        }
}

fn event(change: &Change) -> Event {
    Event::default().data(serde_json::to_string(change).unwrap_or_else(|_| "{}".into()))
}

async fn events(State(state): State<AppState>, Reader(auth): Reader) -> impl IntoResponse {
    struct Listen {
        state: AppState,
        auth: Auth,
        rx: tokio::sync::broadcast::Receiver<Change>,
        stop: tokio::sync::watch::Receiver<bool>,
        recheck: tokio::time::Interval,
    }
    let mut recheck = tokio::time::interval(RECHECK);
    recheck.reset();
    let listen = Listen {
        rx: state.hub.subscribe(),
        stop: state.shutdown_signal(),
        state,
        auth,
        recheck,
    };
    let stream = futures::stream::unfold(listen, |mut l| async move {
        loop {
            tokio::select! {
                _ = AppState::stopping(&mut l.stop) => return None,
                _ = l.recheck.tick() => {
                    if !crate::auth::still_valid(&l.state, &l.auth).await {
                        return None;
                    }
                }
                got = l.rx.recv() => match got {
                    Ok(change) => {
                        // A change to the listener's own account may have disabled it.
                        if change.topic == "users"
                            && change.owner.as_deref() == Some(l.auth.username())
                            && !crate::auth::still_valid(&l.state, &l.auth).await
                        {
                            return None;
                        }
                        if visible(&l.auth, &change) {
                            return Some((Ok(event(&change)), l));
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        // Changes were dropped for this slow listener: ask it to fetch everything.
                        let resync = Change { topic: "resync".into(), id: None, owner: None };
                        return Some((Ok(event(&resync)), l));
                    }
                    Err(RecvError::Closed) => return None,
                },
            }
        }
    });
    // A proxy in front may hold a response's headers back until its body's first bytes (a
    // Cloudflare tunnel does), and a browser's `EventSource` is not open until it has them: with
    // nothing sent before the first change, a quiet platform would look disconnected for as long
    // as the keepalive interval. A comment at once opens the stream.
    let open =
        futures::stream::once(async { Ok::<_, Infallible>(Event::default().comment("open")) });
    (
        [UNBUFFERED],
        Sse::new(open.chain(stream))
            .keep_alive(KeepAlive::new().interval(KEEPALIVE).text("keepalive")),
    )
}
