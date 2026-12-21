//! The gateway: routes by `Host`, enforces each route's access, serves the status and sign-in
//! pages, and proxies to services or renders control pages.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use chrono::Utc;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body::Body;
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use quark_model::service::{Access, ServiceState};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::time::Instant;
use url::Url;

use crate::body::{BoxError, GatewayBody};
use crate::control;
use crate::forward::{
    ClientInfo, ForwardError, ForwardOptions, Forwarder, ForwarderConfig, Upstream,
};
use crate::limiter::{Limiter, LoginLimit};
use crate::metrics::{Metrics, RouteLabels};
use crate::pages::{self, redirect};
use crate::sign::{Keys, Purpose, nonce, secrets_equal};
use crate::traits::{
    Controls, Identity, LookupError, OwnSite, PortRoutes, Route, RouteTarget, Routes, Secrets,
    TrustedPeers, Via,
};

/// The cookie on HTTPS, where the `__Host-` prefix makes browsers insist it is host-only,
/// `Secure` and for the whole site.
pub const COOKIE_SECURE: &str = "__Host-quark_gateway";
/// The cookie on plain HTTP, where `__Host-` cookies are refused.
pub const COOKIE_PLAIN: &str = "quark_gateway";
/// Where the dashboard serves single sign-on for the gateway; see [`Gateway::authorize`].
pub const AUTHORIZE_PATH: &str = "/gateway/authorize";
/// The request header carrying the signed-in username to a service.
pub const USER_HEADER: &str = "x-quark-user";
/// Where every gateway hostname answers the reachability probe; see [`Gateway::probe_answer`].
pub const PROBE_PATH: &str = "/_quark/probe";
/// Cookies with these prefixes are Quark's own (the dashboard's session and CSRF cookies, the
/// gateway's sign-ins): the gateway never forwards them to a service and never lets a service
/// set them.
pub const QUARK_COOKIE_PREFIXES: [&str; 3] = ["quark_", "__Host-quark_", "__Secure-quark_"];

const GRANT_TTL_SECS: i64 = 60;
const FORM_LIMIT: usize = 8 * 1024;

/// How the gateway is set up.
#[derive(Clone)]
pub struct GatewayConfig {
    /// How people reach the dashboard (`QUARK_BASE_URL`). Single sign-on redirects there.
    pub base_url: String,
    /// The dashboard's sign-in page, relative to `base_url`. It receives `?next=<path>` and
    /// sends the person back there once they are signed in.
    pub sign_in_path: String,
    /// `QUARK_GATEWAY_PRIVATE_URL`, like `http://{label}.203-0-113-7.sslip.io:30081`. When set,
    /// single sign-on only returns to private hostnames on its scheme and port.
    pub private_url: Option<String>,
    /// The secret all of the gateway's signatures derive from. At least 32 bytes.
    pub secret: Vec<u8>,
    /// How long a sign-in lasts.
    pub session_ttl: Duration,
    /// How long an access decision or a password fingerprint is reused before asking again.
    pub access_cache_ttl: Duration,
    pub forward: ForwarderConfig,
    pub login_limit: LoginLimit,
    /// The most routes with metrics at once.
    pub metrics_max_routes: usize,
    /// Whose forwarding headers to believe on a listener that takes them. `None` believes
    /// every peer of such a listener.
    pub trusted_peers: Option<Arc<dyn TrustedPeers>>,
    /// Quark's own address, answered by Quark itself. `None` answers only routes.
    pub own_site: Option<Arc<dyn OwnSite>>,
    /// Routing by port on listeners made with [`Listener::port`]. `None`: such listeners know
    /// no route.
    pub port_routes: Option<Arc<dyn PortRoutes>>,
}

impl std::fmt::Debug for GatewayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayConfig")
            .field("base_url", &self.base_url)
            .field("sign_in_path", &self.sign_in_path)
            .field("private_url", &self.private_url)
            .field("session_ttl", &self.session_ttl)
            .field("access_cache_ttl", &self.access_cache_ttl)
            .field("forward", &self.forward)
            .field("trusted_peers", &self.trusted_peers.is_some())
            .field("own_site", &self.own_site.is_some())
            .field("port_routes", &self.port_routes.is_some())
            .finish_non_exhaustive()
    }
}

impl GatewayConfig {
    /// A configuration with the defaults: twelve-hour sign-ins, the default timeouts and limits.
    pub fn new(base_url: impl Into<String>, secret: impl Into<Vec<u8>>) -> GatewayConfig {
        GatewayConfig {
            base_url: base_url.into(),
            sign_in_path: "/login".into(),
            private_url: None,
            secret: secret.into(),
            session_ttl: Duration::from_secs(12 * 3600),
            access_cache_ttl: Duration::from_secs(10),
            forward: ForwarderConfig::default(),
            login_limit: LoginLimit::default(),
            metrics_max_routes: 5000,
            trusted_peers: None,
            own_site: None,
            port_routes: None,
        }
    }
}

/// The configuration cannot work.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("the gateway's signing secret must be at least 32 bytes; it is {0}")]
    ShortSecret(usize),
    #[error("the base URL \"{0}\" is not an http or https URL")]
    BadBaseUrl(String),
    #[error(
        "the private gateway URL \"{0}\" is not an http or https URL with {{label}} in its host"
    )]
    BadPrivateUrl(String),
}

/// Which of the two listeners a connection came in on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listener {
    /// The listener the tunnel talks to: it answers published hostnames only.
    pub public: bool,
    /// Believe `X-Forwarded-Proto`, `X-Forwarded-For` and `CF-Connecting-IP` from the peer:
    /// true behind the tunnel or a TLS-terminating proxy, false when clients connect directly.
    pub trust_forwarded: bool,
    /// A listener on one port of the port range: its requests are for the route holding the
    /// port, whatever their `Host` says.
    pub port: Option<u16>,
}

impl Listener {
    /// The private listener, reached directly.
    pub const fn private() -> Listener {
        Listener {
            public: false,
            trust_forwarded: false,
            port: None,
        }
    }

    /// The public listener, reached through the tunnel connector.
    pub const fn public() -> Listener {
        Listener {
            public: true,
            trust_forwarded: true,
            port: None,
        }
    }

    /// A private listener on `port` of the port range, reached directly.
    pub const fn port(port: u16) -> Listener {
        Listener {
            public: false,
            trust_forwarded: false,
            port: Some(port),
        }
    }
}

/// Where a request came from.
#[derive(Clone, Copy, Debug)]
pub struct ConnInfo {
    pub peer: SocketAddr,
    pub listener: Listener,
}

/// What the gateway knows about one request before routing it.
#[derive(Clone, Debug)]
pub(crate) struct Ctx {
    /// Lowercase, no port, no trailing dot.
    pub host: String,
    /// As the client sent it, port included: for building addresses back to it.
    pub authority: String,
    pub scheme: &'static str,
    pub client: ClientInfo,
    pub method: Method,
    pub path: String,
    pub query: Option<String>,
    pub wants_json: bool,
    /// A browser loading a page, which can be redirected to sign in.
    pub navigation: bool,
    /// A trusted proxy says the visitor reached the edge over plain HTTP.
    pub edge_plain: bool,
    /// The port of a port-range listener; `host` is then the hostname of the route holding it.
    pub port: Option<u16>,
}

impl Ctx {
    pub fn path_and_query(&self) -> String {
        match &self.query {
            Some(q) => format!("{}?{q}", self.path),
            None => self.path.clone(),
        }
    }

    pub fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.authority)
    }
}

/// Who got in, and how.
#[derive(Clone, Debug)]
pub(crate) struct Principal {
    pub user: Option<String>,
    pub via: Option<Via>,
    /// Ties CSRF tokens to this sign-in.
    pub binding: String,
    /// The request's `Authorization` header was the gateway's credential, not the service's.
    pub consumed_authorization: bool,
}

#[derive(Serialize, Deserialize)]
struct Session {
    /// Hostname.
    h: String,
    /// `p` for password, `q` for Quark sign-in.
    m: char,
    u: Option<String>,
    /// Expiry, Unix seconds.
    x: i64,
    /// Password fingerprint.
    f: Option<String>,
    n: String,
}

#[derive(Serialize, Deserialize)]
struct Grant {
    h: String,
    u: String,
    /// Where to go after.
    p: String,
    x: i64,
    n: String,
}

type Cache<K, V> = Mutex<HashMap<K, (V, Instant)>>;

pub(crate) struct Inner {
    pub cfg: GatewayConfig,
    base: Url,
    private_origin: Option<(String, u16)>,
    pub keys: Keys,
    routes: Arc<dyn Routes>,
    secrets: Arc<dyn Secrets>,
    identity: Arc<dyn Identity>,
    pub controls: Arc<dyn Controls>,
    forwarder: Forwarder,
    limiter: Limiter,
    metrics: Metrics,
    used_grants: Mutex<HashMap<String, i64>>,
    allowed: Cache<(String, String), bool>,
    fingerprints: Cache<(String, String), Option<String>>,
}

/// The gateway. Cheap to clone; every clone shares state.
#[derive(Clone)]
pub struct Gateway {
    pub(crate) inner: Arc<Inner>,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway")
            .field("base_url", &self.inner.cfg.base_url)
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A hostname as routes are keyed: lowercase, without a port or a trailing dot.
pub fn normalize_host(raw: &str) -> String {
    let raw = raw.trim();
    let host = if let Some(rest) = raw.strip_prefix('[') {
        // An IPv6 literal: keep what is inside the brackets.
        rest.split(']').next().unwrap_or("")
    } else {
        raw.rsplit_once(':')
            .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()))
            .map(|(h, _)| h)
            .unwrap_or(raw)
    };
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// A path to go to after signing in, or `/` when the one given could lead elsewhere.
pub(crate) fn safe_next(next: &str) -> String {
    let ok = next.starts_with('/')
        && !next.starts_with("//")
        && !next.starts_with("/\\")
        && !next.starts_with("/_quark/")
        && next.len() <= 2048
        && !next.chars().any(|c| c.is_control() || c == '\\');
    if ok {
        next.to_string()
    } else {
        "/".to_string()
    }
}

fn header_str(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn form_fields(body: &[u8]) -> HashMap<String, String> {
    url::form_urlencoded::parse(body).into_owned().collect()
}

fn query_fields(query: Option<&str>) -> HashMap<String, String> {
    query.map(|q| form_fields(q.as_bytes())).unwrap_or_default()
}

fn pct(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

impl Gateway {
    /// Builds a gateway over the server's implementations of the four traits.
    pub fn new(
        cfg: GatewayConfig,
        routes: Arc<dyn Routes>,
        secrets: Arc<dyn Secrets>,
        identity: Arc<dyn Identity>,
        controls: Arc<dyn Controls>,
    ) -> Result<Gateway, ConfigError> {
        if cfg.secret.len() < 32 {
            return Err(ConfigError::ShortSecret(cfg.secret.len()));
        }
        let base = Url::parse(cfg.base_url.trim_end_matches('/'))
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
            .ok_or_else(|| ConfigError::BadBaseUrl(cfg.base_url.clone()))?;
        let private_origin = match &cfg.private_url {
            None => None,
            Some(t) => {
                let u = Url::parse(&t.replace("{label}", "label"))
                    .ok()
                    .filter(|u| matches!(u.scheme(), "http" | "https") && t.contains("{label}"))
                    .ok_or_else(|| ConfigError::BadPrivateUrl(t.clone()))?;
                let port = u
                    .port_or_known_default()
                    .ok_or_else(|| ConfigError::BadPrivateUrl(t.clone()))?;
                Some((u.scheme().to_string(), port))
            }
        };
        let keys = Keys::derive(&cfg.secret);
        let forwarder = Forwarder::new(cfg.forward.clone());
        let limiter = Limiter::new(cfg.login_limit.clone());
        let metrics = Metrics::new(cfg.metrics_max_routes);
        Ok(Gateway {
            inner: Arc::new(Inner {
                cfg,
                base,
                private_origin,
                keys,
                routes,
                secrets,
                identity,
                controls,
                forwarder,
                limiter,
                metrics,
                used_grants: Mutex::new(HashMap::new()),
                allowed: Mutex::new(HashMap::new()),
                fingerprints: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// The forwarding core this gateway proxies with, for the server to reuse.
    pub fn forwarder(&self) -> &Forwarder {
        &self.inner.forwarder
    }

    /// Per-route request counts and latency, in the Prometheus text format.
    pub fn metrics_text(&self) -> String {
        self.inner.metrics.render()
    }

    /// Serves one listener until `shutdown` resolves, then waits up to ten seconds for requests
    /// in flight. Upgraded connections (WebSockets) are closed at that point.
    pub async fn serve(
        &self,
        listener: TcpListener,
        kind: Listener,
        shutdown: impl Future<Output = ()>,
    ) -> std::io::Result<()> {
        let mut builder = auto::Builder::new(TokioExecutor::new());
        builder
            .http1()
            .timer(TokioTimer::new())
            .header_read_timeout(Duration::from_secs(30));
        let graceful = GracefulShutdown::new();
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, peer) = match accepted {
                        Ok(pair) => pair,
                        Err(e) => {
                            // Usually running out of file descriptors: back off instead of spinning.
                            tracing::warn!("the gateway could not accept a connection: {e}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                    };
                    let _ = stream.set_nodelay(true);
                    let gw = self.clone();
                    let conn_info = ConnInfo { peer, listener: kind };
                    let svc = service_fn(move |req: Request<Incoming>| {
                        let gw = gw.clone();
                        async move { Ok::<_, Infallible>(gw.handle(req, conn_info).await) }
                    });
                    let conn = builder.serve_connection_with_upgrades(TokioIo::new(stream), svc).into_owned();
                    let conn = graceful.watch(conn);
                    tokio::spawn(async move {
                        if let Err(e) = conn.await {
                            tracing::debug!("a gateway connection ended with an error: {e}");
                        }
                    });
                }
                () = &mut shutdown => break,
            }
        }
        tokio::select! {
            () = graceful.shutdown() => {}
            () = tokio::time::sleep(Duration::from_secs(10)) => {
                tracing::info!("the gateway stopped with requests still in flight");
            }
        }
        Ok(())
    }

    fn ctx<B>(&self, req: &Request<B>, conn: ConnInfo) -> Ctx {
        let headers = req.headers();
        let authority = header_str(headers, header::HOST)
            .map(str::to_string)
            .or_else(|| req.uri().authority().map(|a| a.to_string()))
            .unwrap_or_default();
        // On a port of the range the port names the route; `authority` stays what the client
        // used, for addresses back to it. A port no route holds gets a name no route has.
        let host = match conn.listener.port {
            Some(p) => self
                .inner
                .cfg
                .port_routes
                .as_ref()
                .and_then(|r| r.hostname(p))
                .unwrap_or_else(|| format!("port-{p}.unassigned.invalid")),
            None => normalize_host(&authority),
        };
        let peer_ip = conn.peer.ip().to_canonical();
        // Any pod in the cluster can reach the listener and write these headers, so they are
        // believed only from the peers the server vouches for, for the hostname asked.
        let trusted = conn.listener.trust_forwarded
            && self
                .inner
                .cfg
                .trusted_peers
                .as_ref()
                .is_none_or(|p| p.trusted(peer_ip, &host));
        let proto = header_str(headers, "x-forwarded-proto")
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_ascii_lowercase());
        let scheme = if trusted {
            match &proto {
                Some(p) if p == "https" => "https",
                Some(_) => "http",
                None if conn.listener.public => "https",
                None => "http",
            }
        } else {
            "http"
        };
        let edge_plain = trusted && proto.as_deref() == Some("http");
        let (client_ip, forwarded_for) = if trusted {
            let chain = header_str(headers, "x-forwarded-for")
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let from_cf = header_str(headers, "cf-connecting-ip")
                .and_then(|v| v.trim().parse::<IpAddr>().ok());
            let last = chain
                .and_then(|c| c.rsplit(',').next())
                .and_then(|v| v.trim().parse::<IpAddr>().ok());
            let ip = from_cf.or(last).unwrap_or(peer_ip);
            // Cloudflare's connector names the visitor in `CF-Connecting-IP`; without a chain
            // of its own, that address starts the one passed on.
            let ff = match (chain, from_cf) {
                (Some(c), _) => format!("{c}, {peer_ip}"),
                (None, Some(cf)) if cf != peer_ip => format!("{cf}, {peer_ip}"),
                (None, _) => peer_ip.to_string(),
            };
            (ip, ff)
        } else {
            (peer_ip, peer_ip.to_string())
        };
        let accept = header_str(headers, header::ACCEPT).unwrap_or("");
        let wants_html = accept.contains("text/html");
        let wants_json = !wants_html && accept.contains("application/json");
        let method = req.method().clone();
        let navigation = (method == Method::GET || method == Method::HEAD) && wants_html;
        Ctx {
            client: ClientInfo {
                ip: client_ip,
                forwarded_for,
                proto: scheme,
                host: authority.clone(),
            },
            host,
            authority,
            scheme,
            method,
            path: req.uri().path().to_string(),
            query: req.uri().query().map(str::to_string),
            wants_json,
            navigation,
            edge_plain,
            port: conn.listener.port,
        }
    }

    /// The answer to the reachability probe for `nonce`: a digest only this gateway (and
    /// anything holding its secret) can compute. The server asks a name under a domain for
    /// [`PROBE_PATH`] and compares, to learn whether the domain really leads here.
    pub fn probe_answer(&self, nonce: &str) -> String {
        self.inner.keys.digest(Purpose::Probe, &[nonce.as_bytes()])
    }

    fn probe(&self, ctx: &Ctx) -> Response<GatewayBody> {
        let nonce = query_fields(ctx.query.as_deref())
            .remove("nonce")
            .filter(|n| {
                !n.is_empty()
                    && n.len() <= 128
                    && n.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            });
        let Some(nonce) = nonce else {
            let mut r = Response::new(crate::body::full("Give a nonce of letters and digits.\n"));
            *r.status_mut() = StatusCode::BAD_REQUEST;
            return r;
        };
        let mut r = Response::new(crate::body::full(self.probe_answer(&nonce)));
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        r
    }

    /// A request that reached the edge over plain HTTP: reads go to the same address over
    /// HTTPS, anything else is refused, since its body has already crossed the network in the
    /// clear.
    fn upgrade_to_https(&self, ctx: &Ctx) -> Response<GatewayBody> {
        if ctx.method == Method::GET || ctx.method == Method::HEAD {
            return redirect(
                StatusCode::PERMANENT_REDIRECT,
                &format!("https://{}{}", ctx.host, ctx.path_and_query()),
            );
        }
        pages::https_only().into_response(ctx.wants_json)
    }

    /// Answers one request. The server's own listeners call this through [`Gateway::serve`];
    /// it can also be mounted in another router, as long as upgrades are enabled on the
    /// connection for WebSockets to work.
    pub async fn handle<B>(&self, req: Request<B>, conn: ConnInfo) -> Response<GatewayBody>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<BoxError>,
    {
        let started = Instant::now();
        let ctx = self.ctx(&req, conn);
        if ctx.host.is_empty() {
            return pages::unknown_host("this address").into_response(ctx.wants_json);
        }
        if ctx.edge_plain {
            return self.upgrade_to_https(&ctx);
        }
        if ctx.path == PROBE_PATH {
            return self.probe(&ctx);
        }
        if let Some(site) = &self.inner.cfg.own_site
            && site.answers(&ctx.host, conn.listener)
        {
            let (parts, body) = req.into_parts();
            let req = Request::from_parts(parts, crate::body::boxed(body));
            return site.handle(req, ctx.client.clone()).await;
        }
        let route = match self.inner.routes.resolve(&ctx.host).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(host = %ctx.host, "the gateway could not resolve a hostname: {e}");
                return pages::unavailable().into_response(ctx.wants_json);
            }
        };
        let route = match route {
            Some(r) if !conn.listener.public || r.published => r,
            _ => {
                // A password sent to a hostname that does not exist is answered exactly like a
                // wrong password, so trying names and passwords reveals nothing about either.
                if ctx.method == Method::POST && ctx.path == "/_quark/login" {
                    return self.refuse_password(&ctx, &ctx.host, "/").await;
                }
                return pages::unknown_host(&ctx.host).into_response(ctx.wants_json);
            }
        };
        let resp = self.route_request(req, &ctx, &route).await;
        self.inner.metrics.record(
            &RouteLabels {
                owner: route.owner.clone(),
                kind: route.kind(),
                id: route.id.clone(),
                name: route.name.clone(),
            },
            resp.status().as_u16(),
            started.elapsed(),
        );
        resp
    }

    async fn route_request<B>(
        &self,
        req: Request<B>,
        ctx: &Ctx,
        route: &Route,
    ) -> Response<GatewayBody>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<BoxError>,
    {
        let path = ctx.path.as_str();
        if path == "/_quark/logout" && (ctx.method == Method::GET || ctx.method == Method::POST) {
            return self.logout(ctx, route);
        }
        if route.expires_at.is_some_and(|at| at <= Utc::now()) {
            return pages::expired(&route.name).into_response(ctx.wants_json);
        }
        match (ctx.method.clone(), path) {
            (Method::GET | Method::HEAD, "/_quark/login") => {
                return self.login_page(ctx, route).await;
            }
            (Method::POST, "/_quark/login") => return self.login_submit(req, ctx, route).await,
            (_, "/_quark/login") => return method_not_allowed(),
            (Method::GET, "/_quark/callback") => return self.callback(ctx, route).await,
            _ => {}
        }

        let principal = match self.authenticate(req.headers(), ctx, route).await {
            Ok(Ok(p)) => p,
            Ok(Err(resp)) => return resp,
            Err(e) => {
                tracing::warn!(host = %ctx.host, "the gateway could not check access: {e}");
                return pages::unavailable().into_response(ctx.wants_json);
            }
        };

        match &route.target {
            RouteTarget::Control { .. } => control::handle(self, req, ctx, route, &principal).await,
            RouteTarget::Service { upstream, state } => {
                if path.starts_with("/_quark/") || path == "/_quark" {
                    return pages::not_found_path().into_response(ctx.wants_json);
                }
                match state {
                    ServiceState::Running | ServiceState::Degraded => {}
                    ServiceState::Deploying => {
                        return pages::starting(&route.name).into_response(ctx.wants_json);
                    }
                    ServiceState::Stopped => {
                        return pages::stopped(&route.name).into_response(ctx.wants_json);
                    }
                    ServiceState::Suspended => {
                        return pages::suspended(&route.name).into_response(ctx.wants_json);
                    }
                    ServiceState::Expired => {
                        return pages::expired(&route.name).into_response(ctx.wants_json);
                    }
                    ServiceState::Failed => {
                        return pages::failed(&route.name).into_response(ctx.wants_json);
                    }
                }
                // Every cookie of Quark's own stays behind: the gateway's sign-in and, where
                // the dashboard shares a parent domain or a host with services, its session and
                // CSRF cookies, which the browser sends along.
                let mut options = ForwardOptions {
                    remove_header_prefixes: vec!["x-quark-".into()],
                    remove_cookies: vec![COOKIE_SECURE.into(), COOKIE_PLAIN.into()],
                    protect_cookies: vec![COOKIE_SECURE.into(), COOKIE_PLAIN.into()],
                    cookie_prefixes: QUARK_COOKIE_PREFIXES
                        .iter()
                        .map(|p| p.to_string())
                        .collect(),
                    ..ForwardOptions::default()
                };
                // Who the visitor is reaches the service in `X-Forwarded-For`, as the gateway
                // decided it; a raw `CF-Connecting-IP` could be anyone's claim.
                options
                    .remove_headers
                    .push(HeaderName::from_static("cf-connecting-ip"));
                if principal.consumed_authorization
                    || bearer_token(req.headers()).is_some_and(is_quark_token)
                {
                    // A Quark API token is the person's key to all of Quark: never hand it on.
                    options.remove_headers.push(header::AUTHORIZATION);
                }
                if let Some(user) = &principal.user
                    && let Ok(v) = HeaderValue::from_str(user)
                {
                    options
                        .set_headers
                        .insert(HeaderName::from_static(USER_HEADER), v);
                }
                let up = Upstream::http(upstream.host.clone(), upstream.port);
                match self
                    .inner
                    .forwarder
                    .forward(req, &up, &ctx.client, &options)
                    .await
                {
                    Ok(resp) => resp,
                    Err(e) => {
                        match &e {
                            ForwardError::BadRequest(_) => tracing::debug!(host = %ctx.host, "{e}"),
                            _ => tracing::info!(host = %ctx.host, route = %route.id, "{e}"),
                        }
                        pages::upstream_failed(&route.name).into_response(ctx.wants_json)
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Access
    // -----------------------------------------------------------------------------------------

    /// The sign-in cookie's name. Browsers do not keep cookies apart by port, so on a port of
    /// the range each route's cookie has a name of its own and one route's never reaches
    /// another's.
    fn cookie_name(ctx: &Ctx) -> String {
        match ctx.port {
            Some(p) => format!("{COOKIE_PLAIN}_{p}"),
            None if ctx.scheme == "https" => COOKIE_SECURE.to_string(),
            None => COOKIE_PLAIN.to_string(),
        }
    }

    fn session_cookie(&self, ctx: &Ctx, value: &str, max_age: u64) -> HeaderValue {
        let secure = if ctx.scheme == "https" {
            "; Secure"
        } else {
            ""
        };
        let v = format!(
            "{}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}",
            Self::cookie_name(ctx)
        );
        HeaderValue::from_str(&v)
            .unwrap_or_else(|_| HeaderValue::from_static("quark_gateway=; Path=/; Max-Age=0"))
    }

    /// The sign-in a request carries. Only the cookie name this request's scheme and port call
    /// for counts: over HTTPS that is the `__Host-` name, which a browser takes only from the
    /// host itself, so a cookie a sibling site planted under the plain name is no sign-in.
    fn read_session(&self, headers: &HeaderMap, ctx: &Ctx) -> Option<Session> {
        let now = Utc::now().timestamp();
        let ours = Self::cookie_name(ctx);
        for v in headers.get_all(header::COOKIE) {
            let Ok(v) = v.to_str() else { continue };
            for pair in v.split(';') {
                let Some((name, value)) = pair.trim().split_once('=') else {
                    continue;
                };
                if name != ours {
                    continue;
                }
                if let Some(s) = self.inner.keys.verify::<Session>(Purpose::Session, value)
                    && s.h == ctx.host
                    && s.x > now
                {
                    return Some(s);
                }
            }
        }
        None
    }

    /// The fingerprint of a password secret's current value, so a sign-in ends when it changes.
    async fn fingerprint(
        &self,
        owner: &str,
        secret: &str,
        fresh: bool,
    ) -> Result<Option<String>, LookupError> {
        let key = (owner.to_string(), secret.to_string());
        let ttl = self.inner.cfg.access_cache_ttl;
        if !fresh
            && let Some((fp, at)) = lock(&self.inner.fingerprints).get(&key)
            && at.elapsed() < ttl
        {
            return Ok(fp.clone());
        }
        let value = self.inner.secrets.secret(owner, secret).await?;
        let fp = value.map(|v| {
            self.inner.keys.digest(
                Purpose::Fingerprint,
                &[owner.as_bytes(), secret.as_bytes(), v.as_bytes()],
            )
        });
        let mut cache = lock(&self.inner.fingerprints);
        if cache.len() > 10_000 {
            cache.clear();
        }
        cache.insert(key, (fp.clone(), Instant::now()));
        Ok(fp)
    }

    async fn password_matches(&self, route: &Route, given: &[u8]) -> Result<bool, LookupError> {
        let Access::Password { secret } = &route.access else {
            return Ok(false);
        };
        let value = self.inner.secrets.secret(&route.owner, secret).await?;
        Ok(match value {
            Some(v) => !v.as_bytes().is_empty() && secrets_equal(v.as_bytes(), given),
            None => {
                tracing::warn!(route = %route.id, "the password secret {secret} of {} does not exist, so nobody can sign in", route.owner);
                false
            }
        })
    }

    async fn may_use(&self, user: &str, route: &Route, fresh: bool) -> Result<bool, LookupError> {
        let key = (user.to_string(), route.id.clone());
        let ttl = self.inner.cfg.access_cache_ttl;
        if !fresh
            && let Some((ok, at)) = lock(&self.inner.allowed).get(&key)
            && at.elapsed() < ttl
        {
            return Ok(*ok);
        }
        let ok = self.inner.identity.may_use(user, route).await?;
        let mut cache = lock(&self.inner.allowed);
        if cache.len() > 10_000 {
            cache.clear();
        }
        cache.insert(key, (ok, Instant::now()));
        Ok(ok)
    }

    pub(crate) fn authorize_url(&self, ctx: &Ctx) -> String {
        let back = format!("{}{}", ctx.origin(), ctx.path_and_query());
        format!(
            "{}{AUTHORIZE_PATH}?return={}",
            self.inner.base.as_str().trim_end_matches('/'),
            pct(&back)
        )
    }

    /// `Ok(Ok(principal))` to go ahead, `Ok(Err(response))` to answer instead.
    async fn authenticate(
        &self,
        headers: &HeaderMap,
        ctx: &Ctx,
        route: &Route,
    ) -> Result<Result<Principal, Response<GatewayBody>>, LookupError> {
        match &route.access {
            Access::Open => Ok(Ok(Principal {
                user: None,
                via: None,
                binding: "open".into(),
                consumed_authorization: false,
            })),
            Access::Password { secret } => {
                if let Some(s) = self.read_session(headers, ctx)
                    && s.m == 'p'
                {
                    let fp = self.fingerprint(&route.owner, secret, false).await?;
                    if fp.is_some() && s.f == fp {
                        return Ok(Ok(Principal {
                            user: None,
                            via: Some(Via::Password),
                            binding: format!("s:{}", s.n),
                            consumed_authorization: false,
                        }));
                    }
                }
                if let Some(password) = basic_password(headers) {
                    if let Err(wait) = self.inner.limiter.check(ctx.client.ip, &ctx.host) {
                        return Ok(Err(pages::locked_out(wait).into_response(ctx.wants_json)));
                    }
                    if self.password_matches(route, password.as_bytes()).await? {
                        self.inner.limiter.succeed(ctx.client.ip, &ctx.host);
                        let fp = self
                            .fingerprint(&route.owner, secret, true)
                            .await?
                            .unwrap_or_default();
                        return Ok(Ok(Principal {
                            user: None,
                            via: Some(Via::Password),
                            binding: format!("b:{fp}"),
                            consumed_authorization: true,
                        }));
                    }
                    if let Some(wait) = self.inner.limiter.fail(ctx.client.ip, &ctx.host) {
                        return Ok(Err(pages::locked_out(wait).into_response(ctx.wants_json)));
                    }
                    let mut r = pages::login(&route.name, &safe_next(&ctx.path_and_query()), true)
                        .into_response(ctx.wants_json);
                    *r.status_mut() = StatusCode::UNAUTHORIZED;
                    add_basic_challenge(&mut r, ctx);
                    return Ok(Err(r));
                }
                if ctx.navigation {
                    let next = safe_next(&ctx.path_and_query());
                    return Ok(Err(redirect(
                        StatusCode::FOUND,
                        &format!("/_quark/login?next={}", pct(&next)),
                    )));
                }
                let mut r = pages::login(&route.name, "/", false).into_response(ctx.wants_json);
                *r.status_mut() = StatusCode::UNAUTHORIZED;
                add_basic_challenge(&mut r, ctx);
                Ok(Err(r))
            }
            Access::Quark { .. } => {
                if let Some(token) = bearer_token(headers).filter(|t| is_quark_token(t)) {
                    return Ok(match self.inner.identity.user_for_token(token).await? {
                        None => Err(pages::token_refused().into_response(ctx.wants_json)),
                        Some(user) => {
                            if self.may_use(&user, route, false).await? {
                                Ok(Principal {
                                    binding: format!("t:{user}"),
                                    user: Some(user),
                                    via: Some(Via::Token),
                                    consumed_authorization: true,
                                })
                            } else {
                                Err(pages::not_shared(&route.name, &user, &route.owner)
                                    .into_response(ctx.wants_json))
                            }
                        }
                    });
                }
                if let Some(s) = self.read_session(headers, ctx)
                    && s.m == 'q'
                    && let Some(user) = s.u
                {
                    if self.may_use(&user, route, false).await? {
                        return Ok(Ok(Principal {
                            binding: format!("s:{}", s.n),
                            user: Some(user),
                            via: Some(Via::Quark),
                            consumed_authorization: false,
                        }));
                    }
                    return Ok(Err(pages::not_shared(&route.name, &user, &route.owner)
                        .into_response(ctx.wants_json)));
                }
                let url = self.authorize_url(ctx);
                if ctx.navigation {
                    return Ok(Err(redirect(StatusCode::FOUND, &url)));
                }
                Ok(Err(
                    pages::sign_in_needed(&route.name, &url).into_response(ctx.wants_json)
                ))
            }
        }
    }

    async fn login_page(&self, ctx: &Ctx, route: &Route) -> Response<GatewayBody> {
        let q = query_fields(ctx.query.as_deref());
        let next = safe_next(q.get("next").map(String::as_str).unwrap_or("/"));
        match &route.access {
            Access::Password { .. } => {
                pages::login(&route.name, &next, false).into_response(ctx.wants_json)
            }
            Access::Quark { .. } => {
                let mut c = ctx.clone();
                c.path = next;
                c.query = None;
                redirect(StatusCode::FOUND, &self.authorize_url(&c))
            }
            Access::Open => redirect(StatusCode::FOUND, &next),
        }
    }

    async fn refuse_password(&self, ctx: &Ctx, name: &str, next: &str) -> Response<GatewayBody> {
        if let Err(wait) = self.inner.limiter.check(ctx.client.ip, &ctx.host) {
            return pages::locked_out(wait).into_response(ctx.wants_json);
        }
        if let Some(wait) = self.inner.limiter.fail(ctx.client.ip, &ctx.host) {
            return pages::locked_out(wait).into_response(ctx.wants_json);
        }
        pages::login(name, next, true).into_response(ctx.wants_json)
    }

    async fn login_submit<B>(
        &self,
        req: Request<B>,
        ctx: &Ctx,
        route: &Route,
    ) -> Response<GatewayBody>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<BoxError>,
    {
        let fields = match read_form(req).await {
            Some(f) => f,
            None => return self.refuse_password(ctx, &route.name, "/").await,
        };
        let next = safe_next(fields.get("next").map(String::as_str).unwrap_or("/"));
        let Access::Password { secret } = &route.access else {
            return self.refuse_password(ctx, &route.name, &next).await;
        };
        if let Err(wait) = self.inner.limiter.check(ctx.client.ip, &ctx.host) {
            return pages::locked_out(wait).into_response(ctx.wants_json);
        }
        let given = fields.get("password").map(String::as_str).unwrap_or("");
        let ok = match self.password_matches(route, given.as_bytes()).await {
            Ok(ok) => ok,
            Err(e) => {
                tracing::warn!(route = %route.id, "the gateway could not read a password secret: {e}");
                return pages::unavailable().into_response(ctx.wants_json);
            }
        };
        if !ok {
            if let Some(wait) = self.inner.limiter.fail(ctx.client.ip, &ctx.host) {
                return pages::locked_out(wait).into_response(ctx.wants_json);
            }
            return pages::login(&route.name, &next, true).into_response(ctx.wants_json);
        }
        self.inner.limiter.succeed(ctx.client.ip, &ctx.host);
        let fp = match self.fingerprint(&route.owner, secret, true).await {
            Ok(fp) => fp,
            Err(_) => return pages::unavailable().into_response(ctx.wants_json),
        };
        let ttl = self.inner.cfg.session_ttl.as_secs();
        let session = Session {
            h: ctx.host.clone(),
            m: 'p',
            u: None,
            x: Utc::now().timestamp() + ttl as i64,
            f: fp,
            n: nonce(),
        };
        let token = self.inner.keys.sign(Purpose::Session, &session);
        let mut r = redirect(StatusCode::SEE_OTHER, &next);
        r.headers_mut()
            .append(header::SET_COOKIE, self.session_cookie(ctx, &token, ttl));
        r
    }

    async fn callback(&self, ctx: &Ctx, route: &Route) -> Response<GatewayBody> {
        let q = query_fields(ctx.query.as_deref());
        let now = Utc::now().timestamp();
        let grant = q
            .get("grant")
            .and_then(|g| self.inner.keys.verify::<Grant>(Purpose::Grant, g))
            .filter(|g| {
                g.h == ctx.host && g.x >= now && matches!(route.access, Access::Quark { .. })
            });
        let Some(grant) = grant else {
            return pages::stale_grant().into_response(ctx.wants_json);
        };
        {
            let mut used = lock(&self.inner.used_grants);
            used.retain(|_, x| *x >= now);
            if used.insert(grant.n.clone(), grant.x).is_some() {
                return pages::stale_grant().into_response(ctx.wants_json);
            }
        }
        match self.may_use(&grant.u, route, true).await {
            Ok(true) => {}
            Ok(false) => {
                return pages::not_shared(&route.name, &grant.u, &route.owner)
                    .into_response(ctx.wants_json);
            }
            Err(_) => return pages::unavailable().into_response(ctx.wants_json),
        }
        let ttl = self.inner.cfg.session_ttl.as_secs();
        let session = Session {
            h: ctx.host.clone(),
            m: 'q',
            u: Some(grant.u),
            x: now + ttl as i64,
            f: None,
            n: nonce(),
        };
        let token = self.inner.keys.sign(Purpose::Session, &session);
        let mut r = redirect(StatusCode::SEE_OTHER, &safe_next(&grant.p));
        r.headers_mut()
            .append(header::SET_COOKIE, self.session_cookie(ctx, &token, ttl));
        r
    }

    fn logout(&self, ctx: &Ctx, route: &Route) -> Response<GatewayBody> {
        let mut r = pages::signed_out(&route.name).into_response(ctx.wants_json);
        let names = match ctx.port {
            Some(_) => vec![Self::cookie_name(ctx)],
            None => vec![COOKIE_SECURE.to_string(), COOKIE_PLAIN.to_string()],
        };
        for name in names {
            let secure = if name == COOKIE_SECURE {
                "; Secure"
            } else {
                ""
            };
            if let Ok(v) = HeaderValue::from_str(&format!(
                "{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}"
            )) {
                r.headers_mut().append(header::SET_COOKIE, v);
            }
        }
        r
    }

    /// Single sign-on, served by the dashboard at [`AUTHORIZE_PATH`] on the dashboard's own
    /// address. The server mounts it and passes the request's query string and the username
    /// signed in to the dashboard, if any.
    ///
    /// It sends someone who is not signed in to the dashboard's sign-in page, and back here
    /// after. For someone signed in who may use the route, it redirects to `/_quark/callback` on
    /// the service's own hostname with a grant that is signed, bound to that hostname, single
    /// use and valid for a minute. It only ever redirects to a hostname Quark serves with
    /// `quark` access, on the scheme and port that hostname is served on: never anywhere else.
    pub async fn authorize(
        &self,
        query: Option<&str>,
        user: Option<&str>,
    ) -> Response<GatewayBody> {
        let fields = query_fields(query);
        let Some(target) = fields.get("return").and_then(|r| Url::parse(r).ok()) else {
            return pages::bad_return().into_response(false);
        };
        let well_formed = matches!(target.scheme(), "http" | "https")
            && target.username().is_empty()
            && target.password().is_none()
            && matches!(target.host(), Some(url::Host::Domain(_)));
        if !well_formed {
            return pages::bad_return().into_response(false);
        }
        let mut host = normalize_host(target.host_str().unwrap_or(""));
        // Back to a port of the range: the route is the one holding that port, reached on the
        // dashboard's host over plain HTTP.
        let by_port = match (&self.inner.cfg.port_routes, target.port()) {
            (Some(ports), Some(p)) if host == normalize_host(ports.host()) => {
                match ports.hostname(p) {
                    Some(h) => Some((h, p)),
                    None => return pages::bad_return().into_response(false),
                }
            }
            _ => None,
        };
        if let Some((h, _)) = &by_port {
            host = h.clone();
        }
        let route = match self.inner.routes.resolve(&host).await {
            Ok(Some(r)) if matches!(r.access, Access::Quark { .. }) => r,
            Ok(_) => return pages::bad_return().into_response(false),
            Err(_) => return pages::unavailable().into_response(false),
        };
        let port = target.port_or_known_default().unwrap_or(0);
        let origin_ok = if by_port.is_some() {
            target.scheme() == "http" && !route.published
        } else if route.published {
            target.scheme() == "https" && port == 443
        } else {
            match &self.inner.private_origin {
                Some((scheme, p)) => target.scheme() == scheme && port == *p,
                None => true,
            }
        };
        if !origin_ok {
            return pages::bad_return().into_response(false);
        }
        let mut next = target.path().to_string();
        if let Some(q) = target.query() {
            next.push('?');
            next.push_str(q);
        }
        let next = safe_next(&next);

        let Some(user) = user else {
            let back = format!("{AUTHORIZE_PATH}?{}", query.unwrap_or(""));
            let sign_in = format!(
                "{}{}?next={}",
                self.inner.base.as_str().trim_end_matches('/'),
                self.inner.cfg.sign_in_path,
                pct(&back)
            );
            return redirect(StatusCode::FOUND, &sign_in);
        };
        match self.may_use(user, &route, true).await {
            Ok(true) => {}
            Ok(false) => {
                return pages::not_shared(&route.name, user, &route.owner).into_response(false);
            }
            Err(_) => return pages::unavailable().into_response(false),
        }
        let grant = Grant {
            h: host,
            u: user.to_string(),
            p: next,
            x: Utc::now().timestamp() + GRANT_TTL_SECS,
            n: nonce(),
        };
        let token = self.inner.keys.sign(Purpose::Grant, &grant);
        let authority = match (&by_port, target.port()) {
            // The grant names the route; the browser goes back where it came from.
            (Some(_), Some(p)) => format!("{}:{p}", target.host_str().unwrap_or_default()),
            (None, Some(p)) => format!("{}:{p}", grant.h),
            (_, None) => grant.h.clone(),
        };
        redirect(
            StatusCode::FOUND,
            &format!(
                "{}://{authority}/_quark/callback?grant={}",
                target.scheme(),
                pct(&token)
            ),
        )
    }
}

fn method_not_allowed() -> Response<GatewayBody> {
    let mut r = Response::new(crate::body::full("Use GET or POST.\n"));
    *r.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
    r.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD, POST"));
    r
}

/// Asks for the password with HTTP Basic, except on a port of the range. A browser keeps what
/// it answered a challenge with and sends it again to the same host and port without being
/// asked. A port passes to another route when its own goes, so that browser would hand the old
/// password to whatever runs there next. Without the challenge a browser signs in through the
/// form and keeps a cookie that opens this route only; a client that sends Basic unasked still
/// gets in.
fn add_basic_challenge(r: &mut Response<GatewayBody>, ctx: &Ctx) {
    if ctx.port.is_some() {
        return;
    }
    let realm = ctx.host.replace('"', "");
    if let Ok(v) = HeaderValue::from_str(&format!("Basic realm=\"{realm}\", charset=\"UTF-8\"")) {
        r.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let v = header_str(headers, header::AUTHORIZATION)?;
    let (scheme, token) = v.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

fn is_quark_token(t: &str) -> bool {
    t.starts_with("qk_")
}

/// The password of an HTTP Basic `Authorization` header; the user name is ignored.
fn basic_password(headers: &HeaderMap) -> Option<String> {
    let v = header_str(headers, header::AUTHORIZATION)?;
    let (scheme, encoded) = v.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = STANDARD.decode(encoded.trim()).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    Some(
        text.split_once(':')
            .map(|(_, p)| p)
            .unwrap_or("")
            .to_string(),
    )
}

/// Reads an `application/x-www-form-urlencoded` body of at most 8 KiB.
pub(crate) async fn read_form<B>(req: Request<B>) -> Option<HashMap<String, String>>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<BoxError>,
{
    let body = req.into_body();
    let bytes = Limited::new(body, FORM_LIMIT)
        .collect()
        .await
        .ok()?
        .to_bytes();
    Some(form_fields(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_normalized() {
        assert_eq!(
            normalize_host("Demo-Ada.Example.COM:8081"),
            "demo-ada.example.com"
        );
        assert_eq!(normalize_host("demo.example.com."), "demo.example.com");
        assert_eq!(normalize_host("[::1]:8081"), "::1");
        assert_eq!(normalize_host(""), "");
    }

    #[test]
    fn next_paths_never_leave_the_host() {
        assert_eq!(safe_next("/lab?token=1"), "/lab?token=1");
        for bad in [
            "//evil.example",
            "/\\evil.example",
            "https://evil.example",
            "javascript:alert(1)",
            "/_quark/login",
            "/a\nb",
            "/a\\b",
            "",
        ] {
            assert_eq!(safe_next(bad), "/", "{bad:?}");
        }
    }

    #[test]
    fn basic_passwords_ignore_the_user_name() {
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Basic {}", STANDARD.encode("anyone:pa:ss"))).unwrap(),
        );
        assert_eq!(basic_password(&h).as_deref(), Some("pa:ss"));
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer qk_x"),
        );
        assert_eq!(basic_password(&h), None);
        assert_eq!(bearer_token(&h), Some("qk_x"));
    }
}
