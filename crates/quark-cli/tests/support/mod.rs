//! A fake Quark API for driving the real `quark` binary in tests.
//!
//! The fake is an axum server on its own thread. Tests say what each route answers (a queue of
//! replies; the last one repeats), it records every request it gets, and it can be told to fail,
//! stall, or stream. `Quark` runs the built binary against it with a clean environment: tests run
//! inside coding agents, whose environment variables would otherwise change what the command does.

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use serde_json::{Value, json};

/// One answer of the fake.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Wait this long before answering.
    pub delay: Option<Duration>,
    /// Stream the body in these pieces, each after its delay, instead of all at once.
    pub chunks: Option<Vec<(Duration, Vec<u8>)>>,
}

impl Reply {
    pub fn json(status: u16, v: Value) -> Reply {
        Reply {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: serde_json::to_vec(&v).unwrap(),
            delay: None,
            chunks: None,
        }
    }

    pub fn ok(v: Value) -> Reply {
        Reply::json(200, v)
    }

    pub fn empty(status: u16) -> Reply {
        Reply {
            status,
            headers: vec![],
            body: vec![],
            delay: None,
            chunks: None,
        }
    }

    /// Bytes as they are, like a release's tarball.
    pub fn bytes(status: u16, body: Vec<u8>) -> Reply {
        Reply {
            status,
            headers: vec![("content-type".into(), "application/octet-stream".into())],
            body,
            delay: None,
            chunks: None,
        }
    }

    pub fn text(status: u16, s: &str) -> Reply {
        Reply {
            status,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: s.as_bytes().to_vec(),
            delay: None,
            chunks: None,
        }
    }

    /// The API's error body.
    pub fn error(status: u16, code: &str, message: &str) -> Reply {
        Reply::json(
            status,
            json!({"error": {"code": code, "message": message, "retryable": false}}),
        )
    }

    pub fn header(mut self, k: &str, v: &str) -> Reply {
        self.headers.push((k.to_lowercase(), v.to_string()));
        self
    }

    pub fn delay(mut self, d: Duration) -> Reply {
        self.delay = Some(d);
        self
    }

    pub fn stream(status: u16, chunks: Vec<(Duration, &str)>) -> Reply {
        Reply {
            status,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: vec![],
            delay: None,
            chunks: Some(
                chunks
                    .into_iter()
                    .map(|(d, s)| (d, s.as_bytes().to_vec()))
                    .collect(),
            ),
        }
    }
}

/// A request the fake received.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Seen {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn header(&self, k: &str) -> Option<&str> {
        self.headers.get(&k.to_lowercase()).map(String::as_str)
    }

    /// The query as pairs, decoded.
    pub fn params(&self) -> Vec<(String, String)> {
        url::form_urlencoded::parse(self.query.as_bytes())
            .into_owned()
            .collect()
    }

    pub fn param(&self, k: &str) -> Option<String> {
        self.params()
            .into_iter()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v)
    }
}

#[derive(Default)]
struct Inner {
    rules: Vec<(String, String, VecDeque<Reply>)>,
    seen: Vec<Seen>,
}

/// The fake server. Dropping it stops it.
pub struct Fake {
    pub addr: SocketAddr,
    inner: Arc<Mutex<Inner>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Fake {
    pub fn start() -> Fake {
        let inner = Arc::new(Mutex::new(Inner::default()));
        let (addr_tx, addr_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let state = inner.clone();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                addr_tx.send(listener.local_addr().unwrap()).unwrap();
                let app = axum::Router::new().fallback(handle).with_state(state);
                axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        let _ = stop_rx.await;
                    })
                    .await
                    .unwrap();
            });
        });
        let addr = addr_rx.recv().unwrap();
        Fake {
            addr,
            inner,
            stop: Some(stop_tx),
            thread: Some(thread),
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Answers `method path` (the path without `/api/v1`; a trailing `*` matches a prefix) with
    /// these replies in turn; the last one repeats.
    pub fn on(&self, method: &str, path: &str, replies: Vec<Reply>) -> &Fake {
        let full =
            if path.starts_with("/v2") || path.starts_with("/healthz") || path.starts_with("/api/")
            {
                path.to_string()
            } else {
                format!("/api/v1{path}")
            };
        self.inner
            .lock()
            .unwrap()
            .rules
            .push((method.to_string(), full, replies.into()));
        self
    }

    pub fn ok(&self, method: &str, path: &str, v: Value) -> &Fake {
        self.on(method, path, vec![Reply::ok(v)])
    }

    /// Every request so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.inner.lock().unwrap().seen.clone()
    }

    /// Requests to one route.
    pub fn requests(&self, method: &str, path: &str) -> Vec<Seen> {
        let full = format!("/api/v1{path}");
        self.seen()
            .into_iter()
            .filter(|s| s.method == method && (s.path == path || s.path == full))
            .collect()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

async fn handle(
    State(inner): State<Arc<Mutex<Inner>>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    let reply = {
        let mut g = inner.lock().unwrap();
        g.seen.push(Seen {
            method: method.to_string(),
            path: path.clone(),
            query: uri.query().unwrap_or("").to_string(),
            headers: headers
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_str().to_lowercase(),
                        v.to_str().unwrap_or("").to_string(),
                    )
                })
                .collect(),
            body: body.to_vec(),
        });
        let rule = g.rules.iter_mut().rev().find(|(m, p, _)| {
            *m == method.as_str()
                && (*p == path || (p.ends_with('*') && path.starts_with(p.trim_end_matches('*'))))
        });
        match rule {
            Some((_, _, q)) if q.len() > 1 => q.pop_front(),
            Some((_, _, q)) => q.front().cloned(),
            None => None,
        }
    };
    let reply = reply.unwrap_or_else(|| {
        Reply::error(
            404,
            "not_found",
            &format!("The fake has no answer for {method} {path}."),
        )
    });
    if let Some(d) = reply.delay {
        tokio::time::sleep(d).await;
    }
    let mut b = Response::builder().status(StatusCode::from_u16(reply.status).unwrap());
    for (k, v) in &reply.headers {
        b = b.header(k.as_str(), v.as_str());
    }
    match reply.chunks {
        Some(chunks) => {
            let stream = futures::stream::unfold(chunks.into_iter(), |mut it| async move {
                let (d, bytes) = it.next()?;
                tokio::time::sleep(d).await;
                Some((Ok::<_, std::io::Error>(Bytes::from(bytes)), it))
            });
            b.body(Body::from_stream(stream)).unwrap()
        }
        None => b.body(Body::from(reply.body)).unwrap(),
    }
}

/// The result of one run of the binary.
pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    fn from(o: Output) -> Run {
        Run {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).to_string(),
            stderr: String::from_utf8_lossy(&o.stderr).to_string(),
        }
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|e| {
            panic!(
                "stdout is not JSON ({e}):\n{}\nstderr:\n{}",
                self.stdout, self.stderr
            )
        })
    }

    /// The `{"error": ...}` document on stderr.
    pub fn error(&self) -> Value {
        let line = self
            .stderr
            .lines()
            .rev()
            .find(|l| l.starts_with("{\"error\""))
            .unwrap_or_else(|| panic!("no error document on stderr:\n{}", self.stderr));
        serde_json::from_str::<Value>(line).unwrap()["error"].clone()
    }
}

/// The binary with a clean environment and its own configuration directory and home.
pub struct Quark {
    pub home: tempfile::TempDir,
    pub env: Vec<(String, String)>,
    /// The executable to run: the one cargo built, unless a test installed a copy elsewhere.
    pub exe: PathBuf,
}

impl Quark {
    /// Signed in to the fake through the environment.
    pub fn new(fake: &Fake) -> Quark {
        let mut q = Quark::bare();
        q.set("QUARK_SERVER", &fake.url());
        q.set("QUARK_TOKEN", "qk_test_token");
        q
    }

    /// Nothing configured.
    pub fn bare() -> Quark {
        let home = tempfile::tempdir().unwrap();
        let mut q = Quark {
            home,
            env: Vec::new(),
            exe: PathBuf::from(env!("CARGO_BIN_EXE_quark")),
        };
        let h = q.home.path().to_string_lossy().to_string();
        q.set("HOME", &h);
        q.set("QUARK_CONFIG_DIR", &format!("{h}/config"));
        q.set("QUARK_RETRY_BASE_MS", "10");
        q.set("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        // No test looks for a newer release by accident: the tests of `quark update` take this
        // away, and point the command at a feed of their own.
        q.set("QUARK_NO_UPDATE", "1");
        q
    }

    pub fn set(&mut self, k: &str, v: &str) -> &mut Quark {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.to_string(), v.to_string()));
        self
    }

    pub fn unset(&mut self, k: &str) -> &mut Quark {
        self.env.retain(|(a, _)| a != k);
        self
    }

    pub fn config_dir(&self) -> PathBuf {
        self.home.path().join("config")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(&self.exe);
        c.args(args).env_clear().current_dir(self.home.path());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c
    }

    /// Runs with stdin closed. Stdout and stderr are pipes, so the command is "not on a terminal".
    pub fn run(&self, args: &[&str]) -> Run {
        self.run_with_stdin(args, "")
    }

    pub fn run_with_stdin(&self, args: &[&str], stdin: &str) -> Run {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        Run::from(child.wait_with_output().unwrap())
    }

    pub fn spawn(&self, args: &[&str]) -> std::process::Child {
        self.command(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.home.path().join(rel)
    }
}

/// Writes a file under `dir`, creating directories.
pub fn write(dir: &Path, rel: &str, body: &str) -> PathBuf {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    p
}

// ---------------------------------------------------------------------------------------------
// Fixtures. Each is checked against the model type, so a fixture can never drift from the API.
// ---------------------------------------------------------------------------------------------

fn checked<T: serde::de::DeserializeOwned>(v: Value) -> Value {
    if let Err(e) = serde_json::from_value::<T>(v.clone()) {
        panic!(
            "fixture does not match {}: {e}\n{v}",
            std::any::type_name::<T>()
        );
    }
    v
}

pub fn job(id: &str, name: &str, state: &str) -> Value {
    let mut v = json!({
        "id": id, "owner": "ada",
        "spec": {"name": name, "image": "ada/train:1", "command": ["python", "train.py"], "resources": {"cpu": "4", "memory": "16Gi"}},
        "state": state, "cu": {"rate": 8.0, "reserved": 16.0, "used": 1.5},
        "max_runtime": 7200, "attempt": 1, "submitted_at": "2026-01-05T09:00:00Z",
    });
    match state {
        "queued" => {
            v["reason"] = json!("capacity");
            v["queue"] = json!({"position": 2});
        }
        "running" => {
            v["started_at"] = json!("2026-01-05T09:01:00Z");
            v["nodes"] = json!(["worker-1"]);
        }
        "failed" => {
            v["reason"] = json!("exit_code");
            v["exit_code"] = json!(3);
            v["finished_at"] = json!("2026-01-05T09:30:00Z");
        }
        "succeeded" => {
            v["finished_at"] = json!("2026-01-05T09:30:00Z");
        }
        _ => {}
    }
    checked::<quark_model::Job>(v)
}

pub fn page(items: Vec<Value>, next: Option<&str>) -> Value {
    match next {
        Some(c) => json!({"items": items, "next_cursor": c}),
        None => json!({"items": items}),
    }
}

fn window(kind: &str) -> Value {
    json!({"kind": kind, "start": "2026-01-05T00:00:00Z", "end": "2026-01-12T00:00:00Z", "used": 12.5, "reserved": 16.0, "limit": 1000.0, "remaining": 971.5})
}

pub fn estimate(schedulable: bool, violations: Vec<Value>) -> Value {
    checked::<quark_model::Estimate>(json!({
        "rate": 8.0, "max_cost": 16.0, "max_runtime": 7200, "schedulable": schedulable, "fits_now": schedulable,
        "queue_ahead": 0, "week": window("week"), "month": window("month"),
        "within_limits": violations.is_empty(), "violations": violations,
    }))
}

pub fn policy() -> Value {
    serde_json::to_value(quark_model::Policy::default_for(quark_model::Role::Member)).unwrap()
}

pub fn user(name: &str) -> Value {
    checked::<quark_model::User>(json!({
        "id": "u-4kz7n2qf8m", "username": name, "display_name": "Ada", "role": "member", "status": "active",
        "policy": policy(), "created_at": "2026-01-01T00:00:00Z",
    }))
}

pub fn me(name: &str, scopes: &[&str]) -> Value {
    checked::<quark_model::Me>(json!({
        "user": user(name),
        "usage": {"week": window("week"), "month": window("month"), "rate": 8.0},
        "token": {"id": "t-4kz7n2qf8m", "name": "quark on test", "prefix": "qk_test", "scopes": scopes, "created_at": "2026-01-01T00:00:00Z"},
    }))
}

pub fn info() -> Value {
    checked::<quark_model::ServerInfo>(json!({
        "name": "quark", "version": env!("CARGO_PKG_VERSION"), "setup_required": false,
        "base_url": "https://quark.example.com",
        "registry": {"push_host": "quark.example.com", "pull_host": "registry.quark.svc:5000", "insecure": false},
        "gateway": {"private_url": "https://{label}.quark.example.com", "public_domains": []},
        "features": {"registry":true,"metrics": true, "grafana": true, "public_services": false, "native_runtime": false},
    }))
}
