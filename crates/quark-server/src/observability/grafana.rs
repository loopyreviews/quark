//! The only user-facing path to Grafana, plus reconciliation of Quark-owned state.
use super::{Runtime, dashboards, metrics, runtime};
use crate::{
    AppState,
    auth::{self, session},
    error::ApiResult,
};
use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, Method, header},
    response::Response,
};
use quark_gateway::{ClientInfo, ForwardOptions, Upstream};
use quark_model::{ApiError, Role};
use quark_observe::{Grafana, ROLE_HEADER, USER_HEADER, Viewer, grafana_role};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

fn disabled() -> ApiError {
    ApiError::not_configured("Grafana is not ready.")
        .hint("Check QUARK_GRAFANA_URL, QUARK_PROMETHEUS_URL and the Grafana sidecar.")
}

pub(super) async fn proxy(State(s): State<AppState>, req: Request) -> ApiResult<Response> {
    let (mut parts, body) = req.into_parts();
    let door = session::Door::of(&parts, &s);
    // Grafana's own JS cannot add Quark's CSRF header, so the readable cookie is bridged for a
    // request that says which page sent it, and only for a page of Quark's own: one at an
    // address Quark answers at, or at the very address this request asks for, which is the
    // dashboard again behind a node port or a port forward.
    if let Some(origin) = parts.headers.get(header::ORIGIN) {
        let ours = s
            .config
            .addresses()
            .any(|a| origin == a.origin().ascii_serialization().as_str())
            || door.is_origin_of(&parts, origin);
        if !ours || parts.headers.get_all(header::ORIGIN).iter().count() != 1 {
            return Err(ApiError::forbidden("Open Grafana from the Quark dashboard.").into());
        }
        if !parts.headers.contains_key(session::CSRF_HEADER)
            && let Some(csrf) = session::read_cookie(&parts.headers, door.csrf_cookie())
            && let Ok(value) = HeaderValue::from_str(&csrf)
        {
            parts.headers.insert(session::CSRF_HEADER, value);
        }
    }
    let a = auth::authenticate(&mut parts, &s).await?;
    if !a.is_session() {
        return Err(ApiError::forbidden("Open Grafana with a Quark browser session.").into());
    }
    let url = s
        .config
        .metrics
        .grafana_url
        .as_ref()
        .filter(|u| u.scheme() == "http" && u.path() == "/")
        .ok_or_else(disabled)?;
    let r = runtime(&s)?;
    if !r.grafana_ready.load(Ordering::Acquire) {
        return Err(disabled().into());
    }
    let path = parts.uri.path();
    if !a.is_admin() {
        // Grafana serves a generic HTML shell even for inaccessible dashboards.
        // Check direct links too, before loading the shell.
        if let Some(id) = [
            "/grafana/d/",
            "/grafana/d-solo/",
            "/grafana/api/dashboards/uid/",
        ]
        .iter()
        .find_map(|prefix| path.strip_prefix(prefix))
        .and_then(|p| p.split('/').next())
            && !dashboards::owns_uid(&s, &a, id).await?
        {
            return Err(ApiError::forbidden("This dashboard is outside your folder.").into());
        }
        if !matches!(parts.method, Method::GET | Method::HEAD)
            && !(parts.method == Method::POST
                && (path == "/grafana/api/ds/query"
                    || path.starts_with("/grafana/api/datasources/proxy/")))
        {
            return Err(ApiError::forbidden("Use Quark to change dashboards.").into());
        }
    }
    let upstream = Upstream::http(
        url.host_str().ok_or_else(disabled)?,
        url.port_or_known_default().ok_or_else(disabled)?,
    );
    let ip = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(Ipv4Addr::LOCALHOST.into(), |c| c.0.ip());
    // Grafana is told the address it was set up with, whichever of Quark's the page came from.
    let base = &s.config.base_url;
    let client = ClientInfo::direct(
        ip,
        door.scheme(),
        &base[url::Position::BeforeHost..url::Position::AfterPort],
    );
    let mut options = ForwardOptions {
        remove_header_prefixes: vec!["x-webauth-".into(), "x-grafana-".into(), "x-quark-".into()],
        remove_headers: vec![header::AUTHORIZATION, header::COOKIE],
        ..Default::default()
    };
    options.set_headers.insert(
        USER_HEADER,
        HeaderValue::from_str(a.username())
            .map_err(|_| ApiError::forbidden("Invalid account name."))?,
    );
    options.set_headers.insert(
        ROLE_HEADER,
        HeaderValue::from_static(grafana_role(a.user.role)),
    );
    let mut response = r
        .forwarder
        .forward(
            Request::from_parts(parts, body),
            &upstream,
            &client,
            &options,
        )
        .await
        .map_err(|e| {
            r.grafana_ready.store(false, Ordering::Release);
            r.wake.notify_one();
            tracing::warn!(%e,"Grafana request failed");
            ApiError::unavailable("Grafana did not respond.")
                .hint("Check the sidecar and QUARK_GRAFANA_URL.")
        })?
        .map(Body::new);
    response.headers_mut().remove(header::SET_COOKIE);
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    response.headers_mut().append(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'self'"),
    );
    Ok(response)
}

async fn sync(s: &AppState, g: &Grafana) -> anyhow::Result<()> {
    g.health().await?;
    g.ensure_datasource(
        s.config.grafana_datasource_url().as_str(),
        &metrics::secret(s),
    )
    .await?;
    let mut stale: HashSet<_> = g.managed().await?.into_iter().collect();
    let mut platform = false;
    for u in s.store.active_users().await? {
        let folder = g
            .ensure_folder(Viewer {
                username: &u.username,
                role: u.role,
            })
            .await?;
        for d in dashboards::inventory(s, &u, u.is_admin()).await? {
            let id = dashboards::uid(&u, &d.id);
            let destination = if id == "platform" {
                if platform {
                    continue;
                }
                platform = true;
                g.ensure_folder(Viewer {
                    username: "platform",
                    role: Role::Admin,
                })
                .await?
            } else {
                folder.clone()
            };
            stale.remove(&id);
            let mut spec = d.spec;
            // Grafana requires unique titles within each folder.
            if !d.builtin {
                spec.title = Some(format!(
                    "{} ({})",
                    spec.title.as_ref().unwrap_or(&spec.name),
                    spec.name
                ));
            }
            if let Err(e) = g.ensure_dashboard(&destination, &id, &spec).await {
                tracing::warn!(%id,%e,"Cannot synchronize dashboard");
            }
        }
    }
    for id in stale {
        g.delete(&id).await?;
    }
    Ok(())
}

pub(super) async fn reconcile(s: AppState, r: Arc<Runtime>, g: Grafana) {
    let mut changes = s.hub.subscribe();
    loop {
        let result = sync(&s, &g).await;
        let ok = result.is_ok();
        if let Err(e) = result {
            tracing::warn!(error=%e,"Cannot reconcile Grafana yet");
        }
        r.grafana_ready.store(ok, Ordering::Release);
        let changed = async {
            while let Ok(c) = changes.recv().await {
                if matches!(
                    c.topic.as_str(),
                    "pipelines" | "users" | "dashboards" | "jobs" | "services"
                ) {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        };
        tokio::select! {
            _=r.wake.notified()=>{},
            _=changed=>{},
            _=tokio::time::sleep(Duration::from_secs(if ok{60}else{3}))=>{}
        }
    }
}
