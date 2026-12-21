//! Running the gateway: building it over the server's state, its two listeners, single sign-on
//! at `GET /gateway/authorize`, whose forwarding headers to believe, and Quark's own address.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use http_body_util::BodyExt;
use quark_gateway::{
    AUTHORIZE_PATH, ClientInfo, Gateway, GatewayBody, GatewayConfig, Listener, OwnSite,
    TrustedPeers,
};
use tokio::task::JoinHandle;
use tower::ServiceExt;

use super::Exposure;
use super::access::{StoreControls, StoreIdentity, StoreSecrets};
use crate::config::{Cidr, Config};
use crate::error::AppError;
use crate::state::AppState;

/// The purpose of the gateway's signing secret, derived from the master key.
const GATEWAY_PURPOSE: &str = "gateway signing";

/// Whose forwarding headers the public gateway believes: the connectors Quark runs, and the
/// ranges in `QUARK_TRUSTED_PROXIES`.
pub struct Peers {
    cidrs: Vec<Cidr>,
    connectors: RwLock<HashSet<IpAddr>>,
}

impl Peers {
    pub fn new(cidrs: Vec<Cidr>) -> Peers {
        Peers {
            cidrs,
            connectors: RwLock::new(HashSet::new()),
        }
    }

    /// Replaces the addresses of the running connectors.
    pub fn set_connectors(&self, ips: HashSet<IpAddr>) {
        *self.connectors.write().unwrap_or_else(|e| e.into_inner()) = ips;
    }
}

impl TrustedPeers for Peers {
    fn trusted(&self, peer: IpAddr) -> bool {
        let peer = peer.to_canonical();
        self.connectors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&peer)
            || self.cidrs.iter().any(|c| c.contains(peer))
    }
}

/// Whether Quark's own address is answered on the public gateway, and which address that is.
pub struct OwnSiteState {
    host: String,
    active: AtomicBool,
}

impl OwnSiteState {
    pub fn new(config: &Config) -> OwnSiteState {
        OwnSiteState {
            host: config
                .base_url
                .host_str()
                .unwrap_or_default()
                .to_ascii_lowercase(),
            active: AtomicBool::new(false),
        }
    }

    /// The host of `QUARK_BASE_URL`.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Whether the public gateway answers it now.
    pub fn active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    pub(crate) fn set_active(&self, active: bool) {
        let was = self.active.swap(active, Ordering::Relaxed);
        if was != active {
            tracing::info!(host = %self.host, active, "Quark's own address on the public gateway changed");
        }
    }
}

/// Marks a request Quark's API received from its own public gateway, in process. The client
/// address in the request is the visitor the gateway decided on.
#[derive(Clone, Copy, Debug)]
pub struct ViaGateway {
    /// How the visitor reached the edge: `http` or `https`.
    pub proto: &'static str,
}

/// Answers Quark's own address by handing the request to Quark's own router, in process.
struct Site {
    state: AppState,
    own: Arc<OwnSiteState>,
}

#[async_trait]
impl OwnSite for Site {
    fn answers(&self, host: &str, listener: Listener) -> bool {
        listener.public && self.own.active() && host == self.own.host
    }

    async fn handle(&self, req: Request<GatewayBody>, client: ClientInfo) -> Response<GatewayBody> {
        let Some(ex) = Exposure::of(&self.state) else {
            return plain(503, "Quark is starting. Try again shortly.");
        };
        let router = ex
            .router
            .get_or_init(|| crate::app(self.state.clone()))
            .clone();
        let mut req = req.map(axum::body::Body::new);
        // Everything passes through untouched; only who is asking is set, from what the gateway
        // decided, so the audit log and rate limits see the visitor.
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(client.ip, 0)));
        req.extensions_mut().insert(ViaGateway {
            proto: client.proto,
        });
        match router.oneshot(req).await {
            Ok(resp) => resp.map(|b| b.map_err(Into::into).boxed_unsync()),
            Err(never) => match never {},
        }
    }
}

fn plain(status: u16, text: &'static str) -> Response<GatewayBody> {
    let mut resp = Response::new(
        http_body_util::Full::new(bytes::Bytes::from_static(text.as_bytes()))
            .map_err(|never| match never {})
            .boxed_unsync(),
    );
    *resp.status_mut() = http::StatusCode::from_u16(status).unwrap_or(http::StatusCode::OK);
    resp
}

/// The gateway, built once over the server's state.
pub fn gateway(state: &AppState) -> anyhow::Result<Gateway> {
    let ex =
        Exposure::of(state).ok_or_else(|| anyhow::anyhow!("the gateway module is not mounted"))?;
    if let Some(g) = ex.gateway.get() {
        return Ok(g.clone());
    }
    let c = &state.config;
    let mut cfg = GatewayConfig::new(
        c.base_url.as_str().trim_end_matches('/'),
        state.keys.subkey(GATEWAY_PURPOSE).to_vec(),
    );
    cfg.private_url = c.gateway.private_url.clone();
    let timings = ex.timings();
    cfg.session_ttl = timings.session_ttl;
    cfg.access_cache_ttl = timings.access_cache_ttl;
    cfg.trusted_peers = Some(ex.peers.clone());
    if c.gateway.ports.is_some() {
        cfg.port_routes = Some(ex.ports.clone());
    }
    cfg.own_site = Some(Arc::new(Site {
        state: state.clone(),
        own: ex.own_site.clone(),
    }));
    let built = Gateway::new(
        cfg,
        ex.table.clone(),
        Arc::new(StoreSecrets(state.clone())),
        Arc::new(StoreIdentity(state.clone())),
        Arc::new(StoreControls(state.clone())),
    )
    .map_err(|e| anyhow::anyhow!("the gateway cannot start: {e}"))?;
    // Two first requests may race to build it; either result is the same gateway.
    Ok(ex.gateway.get_or_init(|| built).clone())
}

/// Routes on Quark's own address: single sign-on for services and controls.
pub fn root_routes() -> Router<AppState> {
    Router::new().route(AUTHORIZE_PATH, get(authorize))
}

async fn authorize(State(state): State<AppState>, req: Request) -> Response {
    let (mut parts, _) = req.into_parts();
    let user = crate::auth::authenticate(&mut parts, &state)
        .await
        .ok()
        .map(|a| a.user.username);
    let gw = match gateway(&state) {
        Ok(g) => g,
        Err(e) => return AppError::internal(e).into_response(),
    };
    gw.authorize(parts.uri.query(), user.as_deref())
        .await
        .map(axum::body::Body::new)
}

async fn stopped(state: AppState) {
    let mut rx = state.shutdown_signal();
    AppState::stopping(&mut rx).await;
}

/// Serves the private and public listeners until the server stops.
pub fn serve_std(
    state: &AppState,
    private: std::net::TcpListener,
    public: std::net::TcpListener,
) -> anyhow::Result<Vec<JoinHandle<()>>> {
    let private = tokio::net::TcpListener::from_std(private)?;
    let public = tokio::net::TcpListener::from_std(public)?;
    serve_on(state, private, public)
}

/// Serves the gateway on two listeners already bound, until the server stops.
pub fn serve_on(
    state: &AppState,
    private: tokio::net::TcpListener,
    public: tokio::net::TcpListener,
) -> anyhow::Result<Vec<JoinHandle<()>>> {
    let gw = gateway(state)?;
    let mut tasks = Vec::new();
    for (listener, kind, name) in [
        (private, Listener::private(), "private"),
        (public, Listener::public(), "public"),
    ] {
        let gw = gw.clone();
        let st = state.clone();
        if let Ok(addr) = listener.local_addr() {
            tracing::info!(%addr, "the {name} gateway is listening");
        }
        tasks.push(tokio::spawn(async move {
            if let Err(e) = gw.serve(listener, kind, stopped(st)).await {
                tracing::error!(error = %e, "the {name} gateway stopped");
            }
        }));
    }
    Ok(tasks)
}

/// Serves every port of the port range, each for the route that holds it, until the server
/// stops.
pub fn serve_ports(
    state: &AppState,
    listeners: Vec<std::net::TcpListener>,
) -> anyhow::Result<Vec<JoinHandle<()>>> {
    let gw = gateway(state)?;
    if let (Some(first), Some(last)) = (listeners.first(), listeners.last()) {
        tracing::info!(
            first = %first.local_addr()?,
            last = %last.local_addr()?,
            "the gateway is listening on its port range"
        );
    }
    let mut tasks = Vec::with_capacity(listeners.len());
    for listener in listeners {
        let port = listener.local_addr()?.port();
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let gw = gw.clone();
        let st = state.clone();
        tasks.push(tokio::spawn(async move {
            if let Err(e) = gw.serve(listener, Listener::port(port), stopped(st)).await {
                tracing::error!(error = %e, port, "the gateway stopped listening on a port");
            }
        }));
    }
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_are_connectors_and_ranges() {
        let p = Peers::new(vec!["10.0.0.0/8".parse().unwrap()]);
        assert!(p.trusted("10.1.2.3".parse().unwrap()));
        assert!(p.trusted("::ffff:10.1.2.3".parse().unwrap()));
        assert!(!p.trusted("192.0.2.7".parse().unwrap()));
        p.set_connectors(HashSet::from(["192.0.2.7".parse().unwrap()]));
        assert!(p.trusted("192.0.2.7".parse().unwrap()));
        p.set_connectors(HashSet::new());
        assert!(!p.trusted("192.0.2.7".parse().unwrap()));
    }
}
