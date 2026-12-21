//! Exposure, end to end: the server with its gateway listeners, services and controls answered
//! through them, integrations against the Cloudflare mock and local stand-ins, tunnel
//! connectors on the fake cluster, and Quark's own address through the public gateway.
//!
//! Services run as small local servers: the upstream seam is pointed at them by id. The probe
//! is pointed at the server's own public gateway on 127.0.0.1.

mod controls;
mod domains;
mod forwarding;
mod gateway;
mod integrations;
mod metrics;
mod own_address;
mod ports;
mod same_site;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::Request as AxRequest;
use axum::response::IntoResponse;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{HeaderMap, Method, Request};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use quark_gateway::UpstreamAddr;
use quark_model::AuditEvent;
use quark_server::clock::ManualClock;
use quark_server::cluster::FakeCluster;
use quark_server::exposure::{Exposure, Outside, Timings};
use quark_server::state::Parts;
use quark_server::{AppState, Config};
use quark_store::{AuditFilter, Store};
use serde_json::{Value, json};

pub const SETUP_TOKEN: &str = "setup-token-for-tests-0123456789";
pub const PASSWORD: &str = "correct-horse-battery";
/// The dashboard's address in these tests.
pub const BASE_HOST: &str = "quark.example.com";
/// The private gateway's address pattern in these tests.
pub const PRIVATE_URL: &str = "http://{label}.gw.example.com:8081";

pub fn test_node(name: &str, cpu: u32, memory: u64) -> quark_kube::NodeObservation {
    let capacity = quark_model::Resources::new(cpu, memory, 0);
    quark_kube::NodeObservation {
        name: name.into(),
        ready: true,
        capacity,
        allocatable: capacity,
        labels: [("kubernetes.io/hostname".to_string(), name.to_string())].into(),
        ..Default::default()
    }
}

/// A running server with its gateway.
pub struct Edge {
    pub api: SocketAddr,
    pub private: SocketAddr,
    pub public: SocketAddr,
    pub state: AppState,
    pub ex: Arc<Exposure>,
    pub clock: Arc<ManualClock>,
    pub cluster: Arc<FakeCluster>,
    /// Where each service's traffic goes, by service id.
    pub upstreams: Arc<Mutex<HashMap<String, UpstreamAddr>>>,
    client: Client<HttpConnector, Full<Bytes>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    _dir: tempfile::TempDir,
}

impl Edge {
    pub async fn start() -> Edge {
        Edge::start_with(|_| {}).await
    }

    pub async fn start_with(adjust: impl FnOnce(&mut Config)) -> Edge {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::for_tests(dir.path(), SETUP_TOKEN);
        config.base_url = url::Url::parse(&format!("https://{BASE_HOST}")).unwrap();
        config.gateway_listen = "127.0.0.1:0".parse().unwrap();
        config.public_gateway_listen = "127.0.0.1:0".parse().unwrap();
        config.gateway.private_url = Some(PRIVATE_URL.into());
        adjust(&mut config);
        let store = Store::open(dir.path()).await.unwrap();
        let clock = Arc::new(ManualClock::new(chrono::Utc::now()));
        let cluster = Arc::new(FakeCluster::scripted());
        // As on a real cluster: the namespace Quark is installed in was made by whoever
        // installed it, and is not Quark's to make or adopt.
        cluster.add_namespace(&config.namespace);
        cluster.add_node(test_node("node-a", 8000, 16384));
        let (state, _) = AppState::new(Parts {
            store,
            config,
            cluster: cluster.clone(),
            clock: clock.clone(),
        })
        .await
        .unwrap();
        quark_server::control::nodes::pass(&state).await.unwrap();

        let ex = Exposure::of(&state).expect("the exposure modules are mounted");
        ex.set_timings(Timings {
            session_ttl: Duration::from_secs(3),
            access_cache_ttl: Duration::from_millis(1),
        });
        let upstreams: Arc<Mutex<HashMap<String, UpstreamAddr>>> = Arc::default();
        let map = upstreams.clone();
        ex.set_upstream_override(Some(Arc::new(move |id: &str| {
            map.lock().unwrap().get(id).cloned()
        })));

        // Take the ports as the server does, then start what the modules run.
        for m in &state.modules {
            m.prepare(&state).unwrap();
        }
        let (private, public) = ex.gateway_addrs().expect("the gateway took its ports");
        let mut outside = Outside::default();
        outside.probe.scheme = "http".into();
        outside.probe.port = Some(public.port());
        outside.probe.resolve = Some(vec!["127.0.0.1".parse().unwrap()]);
        outside.probe.allow_internal = true;
        outside.probe.timeout = Duration::from_secs(3);
        outside.cloudflare_retry = quark_cloudflare::RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            max_retry_after: Duration::from_secs(1),
        };
        ex.set_outside(outside);
        for m in &state.modules {
            m.start(&state);
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(quark_server::serve(listener, state.clone(), async move {
            let _ = rx.await;
        }));
        Edge {
            api,
            private,
            public,
            state,
            ex,
            clock,
            cluster,
            upstreams,
            client: Client::builder(TokioExecutor::new()).build_http(),
            stop: Some(tx),
            _dir: dir,
        }
    }

    /// Points the probe and Cloudflare at what a test runs.
    pub fn outside(&self, f: impl FnOnce(&mut Outside)) {
        let mut o = self.ex.outside();
        f(&mut o);
        self.ex.set_outside(o);
    }

    /// A request to the API.
    pub fn api(&self, method: Method, path: &str) -> Req<'_> {
        Req::new(self, self.api, method, path)
    }

    /// A request to the private gateway for `host`.
    pub fn private(&self, method: Method, host: &str, path: &str) -> Req<'_> {
        Req::new(self, self.private, method, path).header("host", host)
    }

    /// A request to the gateway's listener on `port` of the port range, addressed as people
    /// do: the dashboard's host with the port.
    pub fn on_port(&self, method: Method, port: u16, path: &str) -> Req<'_> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        Req::new(self, addr, method, path).header("host", &format!("{BASE_HOST}:{port}"))
    }

    /// A request to the public gateway for `host`.
    pub fn public(&self, method: Method, host: &str, path: &str) -> Req<'_> {
        Req::new(self, self.public, method, path).header("host", host)
    }

    /// Creates the first admin, `ada`, and returns their session.
    pub async fn setup(&self) -> Session {
        let r = self
            .api(Method::POST, "/api/v1/auth/setup")
            .json(json!({"setup_token": SETUP_TOKEN, "username": "ada", "email": "ada@example.com", "password": PASSWORD}))
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.session()
    }

    /// Creates `username` with `role` and signs them in.
    pub async fn user(&self, admin: &Session, username: &str, role: &str) -> Session {
        let r = self
            .api(Method::POST, "/api/v1/users")
            .session(admin)
            .json(json!({"username": username, "role": role, "password": PASSWORD}))
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        let r = self
            .api(Method::POST, "/api/v1/auth/login")
            .json(json!({"login": username, "password": PASSWORD}))
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.session()
    }

    /// An API token of the session's user.
    pub async fn token(&self, s: &Session, name: &str) -> String {
        let r = self
            .api(Method::POST, "/api/v1/tokens")
            .session(s)
            .json(json!({"name": name}))
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()["secret"].as_str().unwrap().to_string()
    }

    /// Sets one of the session user's secrets.
    pub async fn secret(&self, s: &Session, name: &str, value: &str) {
        let r = self
            .api(Method::PUT, &format!("/api/v1/secrets/{name}"))
            .session(s)
            .json(json!({"value": value}))
            .send()
            .await;
        assert!(r.status < 300, "{}", r.text());
    }

    /// Creates a service, runs its pods, points it at `upstream` and waits for the gateway to
    /// know it. Returns the service as the API shows it.
    pub async fn running_service(
        &self,
        s: &Session,
        owner: &str,
        spec: Value,
        upstream: SocketAddr,
    ) -> Value {
        let r = self
            .api(Method::POST, "/api/v1/services")
            .session(s)
            .json(spec)
            .send()
            .await;
        assert_eq!(r.status, 201, "{}", r.text());
        let id = r.json()["id"].as_str().unwrap().to_string();
        self.upstreams.lock().unwrap().insert(
            id.clone(),
            UpstreamAddr {
                host: upstream.ip().to_string(),
                port: upstream.port(),
            },
        );
        self.settle().await;
        self.run_pods(owner, &id).await;
        self.settle().await;
        self.refresh().await;
        let r = self
            .api(Method::GET, &format!("/api/v1/services/{id}"))
            .session(s)
            .send()
            .await;
        assert_eq!(r.json()["state"], "running", "{}", r.text());
        r.json()
    }

    /// Every controller once.
    pub async fn settle(&self) {
        quark_server::control::settle(&self.state).await.unwrap();
    }

    /// Rebuilds the gateway's route table now.
    pub async fn refresh(&self) {
        quark_server::exposure::table::refresh(&self.state)
            .await
            .unwrap();
    }

    pub async fn run_pods(&self, owner: &str, id: &str) {
        use quark_kube::Cluster;
        for p in self.cluster.list_pods(Some(id)).await.unwrap() {
            self.cluster
                .set_running(&format!("quark-{owner}"), &p.name)
                .unwrap();
        }
    }

    /// The connector pods in the fake cluster.
    pub async fn connectors(&self) -> Vec<quark_kube::PodObservation> {
        use quark_kube::Cluster;
        self.cluster.connectors().await.unwrap()
    }

    /// Marks every connector running at `ip` and lets the connector loop see it.
    pub async fn run_connectors(&self, ip: &str) {
        for p in self.connectors().await {
            self.cluster.set_running(&p.namespace, &p.name).unwrap();
            self.cluster
                .set_addresses(&p.namespace, &p.name, ip.into(), "192.0.2.1".into())
                .unwrap();
        }
        quark_server::exposure::connector::sync(&self.state)
            .await
            .unwrap();
    }

    pub async fn audit_log(&self) -> Vec<AuditEvent> {
        self.state
            .store
            .list_audit(&AuditFilter {
                limit: 500,
                ..Default::default()
            })
            .await
            .unwrap()
    }

    pub async fn last_audit(&self, action: &str) -> AuditEvent {
        self.audit_log()
            .await
            .into_iter()
            .find(|e| e.action == action)
            .unwrap_or_else(|| panic!("no audit entry {action}"))
    }

    /// Waits until `check` holds, polling, for at most five seconds.
    pub async fn eventually<F, Fut>(&self, what: &str, mut check: F)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        for _ in 0..100 {
            if check().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what} did not happen within five seconds");
    }
}

impl Drop for Edge {
    fn drop(&mut self) {
        self.state.begin_shutdown();
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub cookie: String,
    pub csrf: String,
}

pub struct Req<'a> {
    edge: &'a Edge,
    addr: SocketAddr,
    method: Method,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
}

impl<'a> Req<'a> {
    fn new(edge: &'a Edge, addr: SocketAddr, method: Method, path: &str) -> Req<'a> {
        Req {
            edge,
            addr,
            method,
            path: path.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub fn bearer(self, token: &str) -> Self {
        self.header("authorization", &format!("Bearer {token}"))
    }

    pub fn session(self, s: &Session) -> Self {
        let c = format!("quark_session={}; quark_csrf={}", s.cookie, s.csrf);
        self.header("cookie", &c).header("x-quark-csrf", &s.csrf)
    }

    /// The same session as a browser sends it at the dashboard's own address over HTTPS, where
    /// its cookies carry the `__Host-` prefix.
    pub fn host_session(self, s: &Session) -> Self {
        let c = format!(
            "__Host-quark_session={}; __Host-quark_csrf={}",
            s.cookie, s.csrf
        );
        self.header("cookie", &c).header("x-quark-csrf", &s.csrf)
    }

    /// Asks for a page, as a browser navigating does.
    pub fn html(self) -> Self {
        self.header("accept", "text/html")
            .header("sec-fetch-mode", "navigate")
    }

    pub fn json(mut self, v: Value) -> Self {
        self.body = Some(serde_json::to_vec(&v).unwrap());
        self.header("content-type", "application/json")
    }

    pub fn form(mut self, body: &str) -> Self {
        self.body = Some(body.as_bytes().to_vec());
        self.header("content-type", "application/x-www-form-urlencoded")
    }

    pub fn request(self) -> Request<Full<Bytes>> {
        let mut b = Request::builder()
            .method(self.method)
            .uri(format!("http://{}{}", self.addr, self.path));
        for (k, v) in &self.headers {
            b = b.header(k.as_str(), v.as_str());
        }
        b.body(Full::new(Bytes::from(self.body.unwrap_or_default())))
            .unwrap()
    }

    pub async fn send(self) -> Resp {
        let client = self.edge.client.clone();
        let req = self.request();
        let resp = tokio::time::timeout(Duration::from_secs(30), client.request(req))
            .await
            .expect("an answer within 30 seconds")
            .unwrap();
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        Resp {
            status,
            headers,
            body,
        }
    }

    /// Sends the request and returns the response as soon as its headers arrive.
    pub async fn open(self) -> hyper::Response<hyper::body::Incoming> {
        let client = self.edge.client.clone();
        let req = self.request();
        tokio::time::timeout(Duration::from_secs(30), client.request(req))
            .await
            .expect("an answer within 30 seconds")
            .unwrap()
    }
}

pub struct Resp {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("not JSON ({}): {}", self.status, self.text()))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    pub fn location(&self) -> String {
        self.header("location").unwrap_or_default().to_string()
    }

    /// The value of the cookie `name` the response sets.
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.headers.get_all("set-cookie").iter().find_map(|c| {
            let c = c.to_str().ok()?;
            let (kv, _) = c.split_once(';').unwrap_or((c, ""));
            let (k, v) = kv.split_once('=')?;
            (k == name).then(|| v.to_string())
        })
    }

    /// The `name=value` of every cookie set, for sending back.
    pub fn jar(&self) -> String {
        self.headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|c| c.to_str().ok()?.split(';').next().map(str::to_string))
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub fn session(&self) -> Session {
        Session {
            cookie: self.cookie("quark_session").expect("a session cookie"),
            csrf: self.cookie("quark_csrf").expect("a CSRF cookie"),
        }
    }

    pub fn code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    pub fn violations(&self) -> Vec<(String, String, String)> {
        self.json()["error"]["violations"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|v| {
                (
                    v["field"].as_str().unwrap_or("").to_string(),
                    v["code"].as_str().unwrap_or("").to_string(),
                    v["message"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    }
}

/// A service spec.
pub fn web(name: &str) -> Value {
    json!({
        "name": name, "image": "registry.example.com/team/web:1", "port": 8080,
        "resources": {"cpu": "500m", "memory": "512Mi"},
    })
}

/// A stand-in service: it answers every request with what it received, as JSON, streams on
/// `/stream`, and sets the cookies named in `?c=` on `/set-cookie`.
pub async fn upstream() -> SocketAddr {
    async fn echo(req: AxRequest) -> axum::response::Response {
        let path = req.uri().path().to_string();
        if path == "/stream" {
            let s = async_stream::stream! {
                for i in 0..3 {
                    yield Ok::<_, std::io::Error>(Bytes::from(format!("chunk {i}\n")));
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            };
            return axum::body::Body::from_stream(s).into_response();
        }
        if path == "/set-cookie" {
            let names = req
                .uri()
                .query()
                .and_then(|q| q.strip_prefix("c="))
                .unwrap_or("")
                .to_string();
            let mut resp = "set".into_response();
            for name in names.split(',').filter(|n| !n.is_empty()) {
                resp.headers_mut()
                    .append("set-cookie", format!("{name}=1; Path=/").parse().unwrap());
            }
            return resp;
        }
        let mut headers = serde_json::Map::new();
        for (k, v) in req.headers() {
            headers.insert(
                k.as_str().to_string(),
                Value::String(v.to_str().unwrap_or("").to_string()),
            );
        }
        let method = req.method().to_string();
        let query = req.uri().query().unwrap_or("").to_string();
        let body = req.into_body().collect().await.unwrap().to_bytes();
        axum::Json(json!({
            "path": path, "query": query, "method": method, "headers": headers,
            "body": String::from_utf8_lossy(&body),
        }))
        .into_response()
    }
    let app = Router::new().fallback(echo);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

/// A stand-in for something that is not Quark answering a domain: `status` and `body` for
/// everything.
pub async fn impostor(status: u16, body: &'static str) -> SocketAddr {
    let app = Router::new().fallback(move || async move {
        (
            axum::http::StatusCode::from_u16(status).unwrap(),
            body.to_string(),
        )
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

/// Declares the domain `domain` (no connector) for `who`, `scope` `user` or `platform`, and
/// returns it.
pub async fn declare(edge: &Edge, who: &Session, name: &str, domain: &str, scope: &str) -> Value {
    let r = edge
        .api(
            Method::POST,
            &format!("/api/v1/integrations/domain?scope={scope}"),
        )
        .session(who)
        .json(json!({"name": name, "domain": domain}))
        .send()
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()
}
