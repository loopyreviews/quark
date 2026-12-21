//! Integration tests: the whole application, served on a local port and driven over HTTP.
//!
//! One test binary with a module per area, so the crate is linked once.

mod audit;
mod avatars;
mod compute;
mod device;
mod errors;
mod events;
mod first_run;
mod idempotency;
mod images;
mod invites;
mod jobs;
mod login;
mod mail;
mod pipelines;
mod resources;
mod scopes;
mod services;
mod settings;
mod tokens;
mod users;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{HeaderMap, Method, Request, StatusCode};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use quark_model::AuditEvent;
use quark_server::clock::ManualClock;
use quark_server::cluster::FakeCluster;
use quark_server::state::Parts;
use quark_server::{AppState, Config};
use quark_store::{AuditFilter, Store};
use serde_json::{Value, json};

pub const SETUP_TOKEN: &str = "setup-token-for-tests-0123456789";
pub const PASSWORD: &str = "correct-horse-battery";

/// A ready node with `cpu` millicores and `memory` MiB, as the fake cluster reports it.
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

pub struct Server {
    pub addr: SocketAddr,
    pub state: AppState,
    pub clock: Arc<ManualClock>,
    pub cluster: Arc<FakeCluster>,
    client: Client<HttpConnector, Full<Bytes>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    pub handle: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    _dir: tempfile::TempDir,
}

impl Server {
    pub async fn start() -> Server {
        Server::start_with(|_| {}).await
    }

    /// Starts a server whose configuration `adjust` may change first.
    pub async fn start_with(adjust: impl FnOnce(&mut Config)) -> Server {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::for_tests(dir.path(), SETUP_TOKEN);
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
        // The nodes controller's first pass, so the store knows the fake's node. Other
        // controller passes run when a test calls them, so tests decide when things happen.
        quark_server::control::nodes::pass(&state).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(quark_server::serve(listener, state.clone(), async move {
            let _ = rx.await;
        }));
        Server {
            addr,
            state,
            clock,
            cluster,
            client: Client::builder(TokioExecutor::new()).build_http(),
            stop: Some(tx),
            handle: Some(handle),
            _dir: dir,
        }
    }

    /// Sends the shutdown signal.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }

    pub fn req(&self, method: Method, path: &str) -> Req<'_> {
        Req {
            server: self,
            method,
            path: path.to_string(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn get(&self, path: &str) -> Req<'_> {
        self.req(Method::GET, path)
    }

    pub fn post(&self, path: &str) -> Req<'_> {
        self.req(Method::POST, path)
    }

    pub fn advance(&self, secs: i64) {
        self.clock.advance(chrono::Duration::seconds(secs));
    }

    /// Creates the first admin, `ada`, and returns their session.
    pub async fn setup(&self) -> Session {
        let r = self
            .post("/api/v1/auth/setup")
            .json(json!({"setup_token": SETUP_TOKEN, "username": "ada", "email": "ada@example.com", "password": PASSWORD}))
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.session()
    }

    pub async fn login(&self, login: &str, password: &str) -> Resp {
        self.post("/api/v1/auth/login")
            .json(json!({"login": login, "password": password}))
            .send()
            .await
    }

    /// Creates `username` with `role` and the test password, and signs them in.
    pub async fn user(&self, admin: &Session, username: &str, role: &str) -> Session {
        let r = self
            .post("/api/v1/users")
            .session(admin)
            .json(json!({"username": username, "role": role, "password": PASSWORD}))
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        let r = self.login(username, PASSWORD).await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.session()
    }

    /// Creates a token for the session's user and returns its secret.
    pub async fn token(&self, s: &Session, name: &str, scopes: &[&str]) -> String {
        let r = self
            .post("/api/v1/tokens")
            .session(s)
            .json(json!({"name": name, "scopes": scopes}))
            .send()
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()["secret"].as_str().unwrap().to_string()
    }

    /// Every controller once: what the loops would do next.
    pub async fn settle(&self) {
        quark_server::control::settle(&self.state).await.unwrap();
    }

    /// Marks every pod of a workload running and ready in the fake cluster.
    pub async fn run_pods(&self, owner: &str, id: &str) {
        use quark_kube::Cluster;
        for p in self.cluster.list_pods(Some(id)).await.unwrap() {
            self.cluster
                .set_running(&format!("quark-{owner}"), &p.name)
                .unwrap();
        }
    }

    /// Ends every pod of a workload with `code` in the fake cluster.
    pub async fn finish_pods(&self, owner: &str, id: &str, code: i32) {
        use quark_kube::Cluster;
        for p in self.cluster.list_pods(Some(id)).await.unwrap() {
            self.cluster
                .finish(&format!("quark-{owner}"), &p.name, code)
                .unwrap();
        }
    }

    /// The whole audit log, newest first.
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

    /// The newest audit entry with `action`.
    pub async fn last_audit(&self, action: &str) -> AuditEvent {
        self.audit_log()
            .await
            .into_iter()
            .find(|e| e.action == action)
            .unwrap_or_else(|| panic!("no audit entry {action}"))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A browser session: the cookie and the CSRF value.
#[derive(Clone, Debug)]
pub struct Session {
    pub cookie: String,
    pub csrf: String,
}

pub struct Req<'a> {
    server: &'a Server,
    method: Method,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
}

impl Req<'_> {
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub fn bearer(self, token: &str) -> Self {
        self.header("authorization", &format!("Bearer {token}"))
    }

    /// The session cookie and the CSRF header, as the dashboard sends them.
    pub fn session(self, s: &Session) -> Self {
        self.cookie_only(s).header("x-quark-csrf", &s.csrf)
    }

    /// The session cookie alone, as a browser would send it on a cross-site request.
    pub fn cookie_only(self, s: &Session) -> Self {
        let c = format!("quark_session={}; quark_csrf={}", s.cookie, s.csrf);
        self.header("cookie", &c)
    }

    pub fn json(mut self, v: Value) -> Self {
        self.body = Some(serde_json::to_vec(&v).unwrap());
        self.header("content-type", "application/json")
    }

    pub fn raw(mut self, body: &[u8], content_type: &str) -> Self {
        self.body = Some(body.to_vec());
        self.header("content-type", content_type)
    }

    fn build(self) -> (Client<HttpConnector, Full<Bytes>>, Request<Full<Bytes>>) {
        let mut b = Request::builder()
            .method(self.method)
            .uri(format!("http://{}{}", self.server.addr, self.path));
        for (k, v) in &self.headers {
            b = b.header(k.as_str(), v.as_str());
        }
        let body = Full::new(Bytes::from(self.body.unwrap_or_default()));
        (self.server.client.clone(), b.body(body).unwrap())
    }

    pub async fn send(self) -> Resp {
        let (client, req) = self.build();
        let resp = tokio::time::timeout(Duration::from_secs(30), client.request(req))
            .await
            .expect("the server answers within 30 seconds")
            .unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        Resp {
            status: status.as_u16(),
            headers,
            body,
        }
    }

    /// Opens a streaming response and returns it once the headers arrive.
    pub async fn stream(self) -> Stream {
        let (client, req) = self.build();
        let resp = client.request(req).await.unwrap();
        Stream {
            status: resp.status(),
            headers: resp.headers().clone(),
            body: resp.into_body(),
            buffer: String::new(),
        }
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

    pub fn set_cookies(&self) -> Vec<String> {
        self.headers
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect()
    }

    fn cookie(&self, name: &str) -> Option<String> {
        self.set_cookies().into_iter().find_map(|c| {
            let (kv, _) = c.split_once(';').unwrap_or((&c, ""));
            let (k, v) = kv.split_once('=')?;
            (k == name).then(|| v.to_string())
        })
    }

    /// The session the response's cookies carry.
    pub fn session(&self) -> Session {
        Session {
            cookie: self.cookie("quark_session").expect("a session cookie"),
            csrf: self.cookie("quark_csrf").expect("a CSRF cookie"),
        }
    }

    /// The error code of a failed request, checking the envelope's shape on the way.
    pub fn code(&self) -> String {
        let v = self.json();
        let e = &v["error"];
        assert!(e["message"].is_string(), "every error has a message: {v}");
        assert!(
            e["request_id"].is_string(),
            "every error has a request id: {v}"
        );
        assert_eq!(
            Some(e["request_id"].as_str().unwrap()),
            self.header("x-request-id"),
            "the body's request id is the header's"
        );
        e["code"].as_str().unwrap().to_string()
    }

    pub fn message(&self) -> String {
        self.json()["error"]["message"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

/// An open server-sent events response.
pub struct Stream {
    pub status: StatusCode,
    pub headers: HeaderMap,
    body: hyper::body::Incoming,
    buffer: String,
}

impl Stream {
    /// The next `data:` line, parsed, or `None` when the stream ends or `wait` passes.
    pub async fn next_event(&mut self, wait: Duration) -> Option<Value> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(pos) = self.buffer.find("\n\n") {
                let block: String = self.buffer.drain(..pos + 2).collect();
                if let Some(data) = block.lines().find_map(|l| l.strip_prefix("data:")) {
                    return Some(serde_json::from_str(data.trim()).unwrap());
                }
                continue;
            }
            let frame = tokio::time::timeout_at(deadline, self.body.frame())
                .await
                .ok()?;
            match frame {
                Some(Ok(f)) => {
                    if let Ok(data) = f.into_data() {
                        self.buffer.push_str(&String::from_utf8_lossy(&data));
                    }
                }
                _ => return None,
            }
        }
    }

    /// Reads until the text so far contains `needle`, or `wait` passes. Returns the text so far.
    pub async fn read_until(&mut self, needle: &str, wait: Duration) -> String {
        let deadline = tokio::time::Instant::now() + wait;
        while !self.buffer.contains(needle) {
            match tokio::time::timeout_at(deadline, self.body.frame()).await {
                Ok(Some(Ok(f))) => {
                    if let Ok(data) = f.into_data() {
                        self.buffer.push_str(&String::from_utf8_lossy(&data));
                    }
                }
                _ => break,
            }
        }
        self.buffer.clone()
    }

    /// Whether the stream ends within `wait`.
    pub async fn ends_within(&mut self, wait: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            match tokio::time::timeout_at(deadline, self.body.frame()).await {
                Err(_) => return false,
                Ok(None) | Ok(Some(Err(_))) => return true,
                Ok(Some(Ok(_))) => {}
            }
        }
    }
}
