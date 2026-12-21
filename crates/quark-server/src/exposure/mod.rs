//! Exposure: the gateway in front of services and controls, the integrations that publish them
//! on public hostnames, the tunnel connectors Quark runs for those, Quark's own address through
//! the public gateway, and controls.
//!
//! Three modules fill three slots of [`crate::ext`] and share one [`Exposure`]:
//!
//! | Module | Slot | Brings |
//! |---|---|---|
//! | [`GatewayModule`] | `gateway` | The private and public listeners, `GET /gateway/authorize`, the in-memory route table |
//! | [`IntegrationsModule`] | `integrations` | `/integrations`, seam (f)'s [`crate::seams::Integrations`], the reconciler, the connectors |
//! | [`ControlsModule`] | `controls` | `/controls`, the `controls` part of a manifest, expiry |
//!
//! # Where requests may go
//!
//! A service's route forwards only to the in-cluster name of that service's own Kubernetes
//! service (`<service id>.quark-<owner>.svc.cluster.local:<port>`), worked out from the id the
//! route belongs to; nothing a user writes in a spec becomes an address. Quark's own cookies and
//! the credentials the gateway consumed never reach a service. Quark's own address on the public
//! gateway goes to Quark itself, in process, with the visitor the gateway decided on.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use axum::Router;
use quark_gateway::{Gateway, UpstreamAddr};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::config::Config;
use crate::ext::{Extensions, Module};
use crate::seams::Seams;
use crate::state::AppState;

pub mod access;
pub mod cloudflare;
pub mod connector;
pub mod controls;
pub mod health;
pub mod integrations;
pub mod ports;
pub mod probe;
pub mod serve;
pub mod table;

pub use table::RouteTable;

/// The hub topic announced when integrations change.
pub const INTEGRATIONS_TOPIC: &str = "integrations";
/// The hub topic announced when controls change.
pub const CONTROLS_TOPIC: &str = "controls";

/// Turns a service id into the address its traffic goes to, in place of the in-cluster name.
/// Tests point services at local ports with it; production never sets one.
pub type UpstreamOverride = Arc<dyn Fn(&str) -> Option<UpstreamAddr> + Send + Sync>;

/// How the server talks to Cloudflare and probes domains. Tests point these at local stand-ins.
#[derive(Clone, Debug)]
pub struct Outside {
    /// The Cloudflare API, `https://api.cloudflare.com/client/v4/` unless a test says otherwise.
    pub cloudflare_api: String,
    pub cloudflare_retry: quark_cloudflare::RetryPolicy,
    /// How the probe reaches a name under a domain.
    pub probe: quark_cloudflare::ProbeSettings,
}

impl Default for Outside {
    fn default() -> Self {
        Outside {
            cloudflare_api: quark_cloudflare::DEFAULT_BASE_URL.into(),
            cloudflare_retry: quark_cloudflare::RetryPolicy::default(),
            probe: quark_cloudflare::ProbeSettings::default(),
        }
    }
}

/// How long the gateway's sign-ins and cached access decisions last. Read once, when the
/// gateway is built; tests shorten them.
#[derive(Clone, Copy, Debug)]
pub struct Timings {
    pub session_ttl: std::time::Duration,
    pub access_cache_ttl: std::time::Duration,
}

impl Default for Timings {
    fn default() -> Self {
        let d = quark_gateway::GatewayConfig::new("http://localhost", vec![0; 32]);
        Timings {
            session_ttl: d.session_ttl,
            access_cache_ttl: d.access_cache_ttl,
        }
    }
}

/// What the exposure modules share, kept in [`Extensions`].
pub struct Exposure {
    /// Hostname to route, in memory, for the gateway's hot path.
    pub table: Arc<RouteTable>,
    /// Whose forwarding headers the public gateway believes.
    pub peers: Arc<serve::Peers>,
    /// Whether Quark's own address is answered on the public gateway now.
    pub own_site: Arc<serve::OwnSiteState>,
    /// What every integration's last reconcile, connector and probe said.
    pub health: health::Health,
    pub(crate) gateway: OnceLock<Gateway>,
    /// The listeners taken in `prepare`, served in `start`.
    listeners: Mutex<Option<(std::net::TcpListener, std::net::TcpListener)>>,
    /// Where the private and public listeners are bound.
    addrs: Mutex<Option<(SocketAddr, SocketAddr)>>,
    /// What each integration's last reconcile published.
    pub(crate) reconciled: Mutex<HashMap<String, cloudflare::Last>>,
    upstream_override: RwLock<Option<UpstreamOverride>>,
    outside: RwLock<Outside>,
    timings: RwLock<Timings>,
    /// One lock per integration, so its reconciles, checks and teardown never overlap.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Held while a new integration is checked against the others and stored.
    pub(crate) creating: tokio::sync::Mutex<()>,
    /// Wakes the reconciler early.
    pub reconcile_now: Notify,
    /// Wakes the connector loop early.
    pub connectors_now: Notify,
    /// Makes the probe loop ask again soon: a connector came up.
    pub probe_now: Notify,
    /// The application, for answering Quark's own address in process.
    pub(crate) router: OnceLock<Router>,
    /// Which route holds which port of `QUARK_GATEWAY_PORTS`.
    pub ports: Arc<ports::PortMap>,
    /// The listeners of the port range taken in `prepare`, served in `start`.
    port_listeners: Mutex<Vec<std::net::TcpListener>>,
}

impl Exposure {
    fn new(config: &Config) -> Exposure {
        Exposure {
            table: Arc::new(RouteTable::default()),
            peers: Arc::new(serve::Peers::new(
                config.gateway.trusted_proxies.clone(),
                crate::work::exposure::own_hostnames_of(config),
            )),
            own_site: Arc::new(serve::OwnSiteState::new(config)),
            health: health::Health::default(),
            gateway: OnceLock::new(),
            listeners: Mutex::new(None),
            addrs: Mutex::new(None),
            reconciled: Mutex::new(HashMap::new()),
            upstream_override: RwLock::new(None),
            outside: RwLock::new(Outside::default()),
            timings: RwLock::new(Timings::default()),
            locks: Mutex::new(HashMap::new()),
            creating: tokio::sync::Mutex::new(()),
            reconcile_now: Notify::new(),
            connectors_now: Notify::new(),
            probe_now: Notify::new(),
            router: OnceLock::new(),
            ports: Arc::new(ports::PortMap::new(config)),
            port_listeners: Mutex::new(Vec::new()),
        }
    }

    /// The shared state, once any exposure module has registered.
    pub fn of(state: &AppState) -> Option<Arc<Exposure>> {
        state.extensions.get::<Exposure>()
    }

    /// Points service `id`'s traffic somewhere else. For tests, which run services as local
    /// servers; takes effect at the next table refresh.
    pub fn set_upstream_override(&self, f: Option<UpstreamOverride>) {
        *self
            .upstream_override
            .write()
            .unwrap_or_else(|e| e.into_inner()) = f;
    }

    pub(crate) fn upstream_override(&self) -> Option<UpstreamOverride> {
        self.upstream_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replaces how the server reaches Cloudflare and probes domains. For tests.
    pub fn set_outside(&self, outside: Outside) {
        *self.outside.write().unwrap_or_else(|e| e.into_inner()) = outside;
    }

    /// Sets the gateway's timings. Only takes effect before the gateway is first built.
    pub fn set_timings(&self, timings: Timings) {
        *self.timings.write().unwrap_or_else(|e| e.into_inner()) = timings;
    }

    pub fn timings(&self) -> Timings {
        *self.timings.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Answers Quark's own address with `router` instead of Quark's application. For tests of
    /// what the handover carries; only takes effect before the first such request.
    pub fn set_own_router(&self, router: Router) {
        let _ = self.router.set(router);
    }

    pub fn outside(&self) -> Outside {
        self.outside
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The lock of one integration.
    pub(crate) fn lock_of(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    /// Where the private and public gateway listen, once the gateway module has taken its
    /// ports.
    pub fn gateway_addrs(&self) -> Option<(SocketAddr, SocketAddr)> {
        *self.addrs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn forget_lock(&self, id: &str) {
        self.locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }
}

/// The shared state, inserted by whichever exposure module registers first. Also installs the
/// TLS crypto provider the Cloudflare client and the probe need, if nothing has yet.
fn shared(extensions: &Extensions, config: &Config) -> Arc<Exposure> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Another thread may have installed one in between; either is fine. The workspace
        // chose ring (no aws-lc toolchain), so its deprecation for lacking post-quantum key
        // exchange is acknowledged here, as in the CLI.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    if let Some(e) = extensions.get::<Exposure>() {
        return e;
    }
    extensions.insert(Exposure::new(config));
    // Just inserted; `get` cannot miss it.
    extensions
        .get::<Exposure>()
        .unwrap_or_else(|| Arc::new(Exposure::new(config)))
}

/// The gateway: its listeners, single sign-on and the route table.
pub struct GatewayModule {
    config: Config,
}

impl GatewayModule {
    pub fn new(config: &Config) -> GatewayModule {
        GatewayModule {
            config: config.clone(),
        }
    }
}

impl Module for GatewayModule {
    fn name(&self) -> &'static str {
        "gateway"
    }

    fn register(&self, _seams: &Seams, extensions: &Extensions) {
        shared(extensions, &self.config);
    }

    fn root(&self) -> Router<AppState> {
        serve::root_routes()
    }

    fn prepare(&self, state: &AppState) -> anyhow::Result<()> {
        let ex = Exposure::of(state)
            .ok_or_else(|| anyhow::anyhow!("the gateway module's state is missing"))?;
        let bind = |variable: &str, addr: std::net::SocketAddr| {
            let l = std::net::TcpListener::bind(addr).map_err(|e| {
                anyhow::anyhow!("{variable}: cannot listen on {addr}: {e}. Free the port or set {variable} to another address.")
            })?;
            l.set_nonblocking(true)
                .map_err(|e| anyhow::anyhow!("{variable}: cannot use {addr}: {e}"))?;
            Ok::<_, anyhow::Error>(l)
        };
        let private = bind("QUARK_GATEWAY_LISTEN", state.config.gateway_listen)?;
        let public = bind(
            "QUARK_PUBLIC_GATEWAY_LISTEN",
            state.config.public_gateway_listen,
        )?;
        let addrs = (private.local_addr()?, public.local_addr()?);
        // Every port of the range, before start-up finishes, so a taken one stops the server
        // with a message naming the variable rather than leaving one route unreachable.
        let mut by_port = Vec::new();
        if let Some(range) = state.config.gateway.ports {
            let ip = state.config.gateway_listen.ip();
            for port in range.first..=range.last {
                by_port.push(bind(
                    "QUARK_GATEWAY_PORTS",
                    std::net::SocketAddr::new(ip, port),
                )?);
            }
        }
        *ex.addrs.lock().unwrap_or_else(|e| e.into_inner()) = Some(addrs);
        *ex.listeners.lock().unwrap_or_else(|e| e.into_inner()) = Some((private, public));
        *ex.port_listeners.lock().unwrap_or_else(|e| e.into_inner()) = by_port;
        Ok(())
    }

    fn start(&self, state: &AppState) -> Vec<JoinHandle<()>> {
        let mut tasks = vec![tokio::spawn(table::run(state.clone()))];
        let Some(ex) = Exposure::of(state) else {
            return tasks;
        };
        let taken = ex
            .listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((private, public)) = taken {
            match serve::serve_std(state, private, public) {
                Ok(t) => tasks.extend(t),
                Err(e) => tracing::error!("the gateway cannot serve: {e:#}"),
            }
        }
        let by_port =
            std::mem::take(&mut *ex.port_listeners.lock().unwrap_or_else(|e| e.into_inner()));
        if !by_port.is_empty() {
            match serve::serve_ports(state, by_port) {
                Ok(t) => tasks.extend(t),
                Err(e) => tracing::error!("the gateway cannot serve its port range: {e:#}"),
            }
        }
        // The gateway's own text is the one source of its request series on /metrics. Without
        // monitoring there is no /metrics to add to, which is not an error.
        if let Ok(gw) = serve::gateway(state)
            && crate::observability::append_metrics(state, move || gw.metrics_text()).is_err()
        {
            tracing::debug!("monitoring is off, so gateway metrics are not exported");
        }
        tasks
    }
}

/// Integrations: the routes, the domains seam, the reconciler and the connectors.
pub struct IntegrationsModule {
    config: Config,
}

impl IntegrationsModule {
    pub fn new(config: &Config) -> IntegrationsModule {
        IntegrationsModule {
            config: config.clone(),
        }
    }
}

impl Module for IntegrationsModule {
    fn name(&self) -> &'static str {
        "integrations"
    }

    fn register(&self, seams: &Seams, extensions: &Extensions) {
        shared(extensions, &self.config);
        seams.set_integrations(Arc::new(integrations::Domains));
    }

    fn api(&self) -> Router<AppState> {
        integrations::routes()
    }

    fn start(&self, state: &AppState) -> Vec<JoinHandle<()>> {
        vec![
            tokio::spawn(cloudflare::run(state.clone())),
            tokio::spawn(connector::run(state.clone())),
            tokio::spawn(probe::run_again(state.clone())),
        ]
    }
}

/// Controls: the routes, the manifest part and expiry.
pub struct ControlsModule {
    config: Config,
}

impl ControlsModule {
    pub fn new(config: &Config) -> ControlsModule {
        ControlsModule {
            config: config.clone(),
        }
    }
}

impl Module for ControlsModule {
    fn name(&self) -> &'static str {
        "controls"
    }

    fn register(&self, seams: &Seams, extensions: &Extensions) {
        shared(extensions, &self.config);
        seams.register_manifest_part(Arc::new(controls::ControlsPart));
    }

    fn api(&self) -> Router<AppState> {
        controls::routes()
    }

    fn start(&self, state: &AppState) -> Vec<JoinHandle<()>> {
        vec![tokio::spawn(controls::run_expiry(state.clone()))]
    }
}

/// Every route, control and integration view announces through these.
pub(crate) fn announce(state: &AppState, topic: &str, owner: Option<&str>) {
    state.hub.changed(topic, None, owner);
}
