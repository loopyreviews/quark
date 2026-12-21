//! Running the gateway: building it over the server's state, its two listeners, single sign-on
//! at `GET /gateway/authorize`, whose forwarding headers to believe, and Quark's own address.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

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

/// What a tunnel connector's forwarding headers are believed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Vouches {
    /// The connector of a platform integration, which an admin set up: every hostname.
    Everything,
    /// The connector of a user's own integration: the names under that integration's domain,
    /// and never one of Quark's own. Whoever owns the tunnel decides what it sends to the
    /// gateway, so it says who visits its owner's names and nobody else's.
    Under(String),
}

/// How long the connectors' addresses are believed after the cluster last listed them. Past
/// this, an address may belong to some other pod by now, so only the ranges are left.
const CONNECTORS_STALE_AFTER: Duration = Duration::from_secs(600);

struct Connectors {
    by_ip: HashMap<IpAddr, Vouches>,
    /// When the cluster last listed them.
    listed: Instant,
}

/// Whose forwarding headers the public gateway believes: the connectors Quark runs, each for
/// the hostnames it may speak for, and the ranges in `QUARK_TRUSTED_PROXIES` for every hostname.
pub struct Peers {
    cidrs: Vec<Cidr>,
    /// The hostnames Quark itself answers on, which no user's connector speaks for.
    own_hosts: Vec<String>,
    connectors: RwLock<Connectors>,
    stale_after: Duration,
}

impl Peers {
    pub fn new(cidrs: Vec<Cidr>, own_hosts: Vec<String>) -> Peers {
        Peers {
            cidrs,
            own_hosts,
            connectors: RwLock::new(Connectors {
                by_ip: HashMap::new(),
                listed: Instant::now(),
            }),
            stale_after: CONNECTORS_STALE_AFTER,
        }
    }

    /// Replaces the addresses of the running connectors with what the cluster lists now.
    pub fn set_connectors(&self, by_ip: HashMap<IpAddr, Vouches>) {
        *self.connectors.write().unwrap_or_else(|e| e.into_inner()) = Connectors {
            by_ip,
            listed: Instant::now(),
        };
    }

    /// What the connector at `peer` is believed for, if one runs there.
    pub fn connector(&self, peer: IpAddr) -> Option<Vouches> {
        let c = self.connectors.read().unwrap_or_else(|e| e.into_inner());
        if c.listed.elapsed() > self.stale_after {
            return None;
        }
        c.by_ip.get(&peer.to_canonical()).cloned()
    }
}

impl TrustedPeers for Peers {
    fn trusted(&self, peer: IpAddr, host: &str) -> bool {
        let peer = peer.to_canonical();
        if self.cidrs.iter().any(|c| c.contains(peer)) {
            return true;
        }
        match self.connector(peer) {
            Some(Vouches::Everything) => true,
            Some(Vouches::Under(domain)) => {
                super::integrations::under(host, &domain)
                    && !self.own_hosts.iter().any(|h| h == host)
            }
            None => false,
        }
    }
}

/// Whether Quark's own addresses are answered on the public gateway, and which hosts they are.
pub struct OwnSiteState {
    hosts: Vec<String>,
    active: AtomicBool,
}

impl OwnSiteState {
    pub fn new(config: &Config) -> OwnSiteState {
        let mut hosts: Vec<String> = Vec::new();
        for url in config.addresses() {
            let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
            if !host.is_empty() && !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        OwnSiteState {
            hosts,
            active: AtomicBool::new(false),
        }
    }

    /// The hosts of `QUARK_BASE_URL` and `QUARK_ALIAS_URLS`, the base address's first.
    pub fn hosts(&self) -> &[String] {
        &self.hosts
    }

    /// Whether the public gateway answers them now.
    pub fn active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    pub(crate) fn set_active(&self, active: bool) {
        let was = self.active.swap(active, Ordering::Relaxed);
        if was != active {
            tracing::info!(hosts = ?self.hosts, active, "Quark's own address on the public gateway changed");
        }
    }
}

/// Answers Quark's own address by handing the request to Quark's own router, in process.
struct Site {
    state: AppState,
    own: Arc<OwnSiteState>,
}

#[async_trait]
impl OwnSite for Site {
    fn answers(&self, host: &str, listener: Listener) -> bool {
        listener.public && self.own.active() && self.own.hosts.iter().any(|h| h == host)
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
        // The gateway also knows how the visitor reached the edge, which decides the names and
        // flags of the session's cookies. From a peer it does not believe it cannot tell, and
        // the request is then judged like one that came straight to the API: by whether it
        // asks for the address `QUARK_BASE_URL` names. So when nothing is known about the
        // connectors for a while, a visitor over HTTPS keeps the names bound to this host.
        if client.proto == "https" {
            req.extensions_mut()
                .insert(crate::auth::session::Door { https: true });
        }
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

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn peers_are_connectors_and_ranges() {
        let p = Peers::new(vec!["10.0.0.0/8".parse().unwrap()], Vec::new());
        assert!(p.trusted(ip("10.1.2.3"), "demo.example.com"));
        assert!(p.trusted(ip("::ffff:10.1.2.3"), "demo.example.com"));
        assert!(!p.trusted(ip("192.0.2.7"), "demo.example.com"));
        p.set_connectors(HashMap::from([(ip("192.0.2.7"), Vouches::Everything)]));
        assert!(p.trusted(ip("192.0.2.7"), "demo.example.com"));
        assert!(p.trusted(ip("::ffff:192.0.2.7"), "demo.example.com"));
        p.set_connectors(HashMap::new());
        assert!(!p.trusted(ip("192.0.2.7"), "demo.example.com"));
    }

    #[test]
    fn a_user_s_connector_speaks_for_its_own_names_only() {
        let p = Peers::new(
            Vec::new(),
            vec!["quark.example.com".into(), "quark.apps.example.net".into()],
        );
        p.set_connectors(HashMap::from([
            (ip("192.0.2.7"), Vouches::Under("apps.example.net".into())),
            (ip("192.0.2.8"), Vouches::Everything),
        ]));
        assert!(p.trusted(ip("192.0.2.7"), "apps.example.net"));
        assert!(p.trusted(ip("192.0.2.7"), "demo.apps.example.net"));
        // Someone else's name, a name that only ends the same way, and the dashboard's.
        assert!(!p.trusted(ip("192.0.2.7"), "demo.example.com"));
        assert!(!p.trusted(ip("192.0.2.7"), "evilapps.example.net"));
        assert!(!p.trusted(ip("192.0.2.7"), "quark.example.com"));
        // Not even a name of Quark's own that falls under the user's domain.
        assert!(!p.trusted(ip("192.0.2.7"), "quark.apps.example.net"));
        assert!(p.trusted(ip("192.0.2.8"), "quark.example.com"));
        assert!(p.trusted(ip("192.0.2.8"), "demo.apps.example.net"));
    }

    #[test]
    fn connectors_nobody_listed_for_a_long_time_are_not_believed() {
        let mut p = Peers::new(vec!["10.0.0.0/8".parse().unwrap()], Vec::new());
        p.stale_after = Duration::ZERO;
        p.set_connectors(HashMap::from([(ip("192.0.2.7"), Vouches::Everything)]));
        std::thread::sleep(Duration::from_millis(5));
        assert!(!p.trusted(ip("192.0.2.7"), "demo.example.com"));
        assert_eq!(p.connector(ip("192.0.2.7")), None);
        // The ranges the operator wrote down do not age.
        assert!(p.trusted(ip("10.1.2.3"), "demo.example.com"));
        // Listing them again is believing them again.
        p.stale_after = Duration::from_secs(600);
        p.set_connectors(HashMap::from([(ip("192.0.2.7"), Vouches::Everything)]));
        assert!(p.trusted(ip("192.0.2.7"), "demo.example.com"));
    }
}
