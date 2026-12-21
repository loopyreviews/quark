//! A gateway on two real listeners, real upstream servers, and a raw HTTP/1.1 client with full
//! control over the `Host` header.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body as AxumBody;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::extract::{Request as AxumRequest, State};
use axum::response::{IntoResponse, Response as AxumResponse};
use axum::routing::{get as route_get, post};
use bytes::Bytes;
use futures::StreamExt;
use http::{HeaderMap, Request, Response};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use quark_gateway::memory::{MemoryControls, MemoryIdentity, MemoryRoutes, MemorySecrets};
use quark_gateway::*;
use quark_model::service::{Access, ServiceState};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

pub const SECRET: &[u8] = b"test-secret-test-secret-test-secret!";
pub const BASE_URL: &str = "https://quark.example.com";

/// Shared state of the upstream test server.
#[derive(Default)]
pub struct UpstreamState {
    pub hits: AtomicUsize,
    /// Released by the test to let a gated stream continue.
    pub gate: Notify,
    /// Signalled by the upstream when the first chunk of an upload arrived.
    pub first_chunk: Notify,
}

pub struct TestUpstream {
    pub addr: SocketAddr,
    pub state: Arc<UpstreamState>,
}

async fn echo(State(st): State<Arc<UpstreamState>>, req: AxumRequest) -> AxumResponse {
    st.hits.fetch_add(1, Ordering::SeqCst);
    let mut headers = BTreeMap::new();
    for (k, v) in req.headers() {
        headers
            .entry(k.as_str().to_string())
            .or_insert_with(Vec::new)
            .push(v.to_str().unwrap_or("").to_string());
    }
    let method = req.method().to_string();
    let uri = req.uri().to_string();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    axum::Json(serde_json::json!({
        "method": method,
        "uri": uri,
        "headers": headers,
        "body": String::from_utf8_lossy(&body),
    }))
    .into_response()
}

async fn upload(State(st): State<Arc<UpstreamState>>, req: AxumRequest) -> AxumResponse {
    let mut stream = req.into_body().into_data_stream();
    let mut total: u64 = 0;
    let mut sum: u64 = 0;
    let mut first = true;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap();
        if first && !chunk.is_empty() {
            first = false;
            st.first_chunk.notify_one();
        }
        total += chunk.len() as u64;
        sum = chunk.iter().fold(sum, |s, b| s.wrapping_add(u64::from(*b)));
    }
    axum::Json(serde_json::json!({"bytes": total, "sum": sum})).into_response()
}

async fn download(req: AxumRequest) -> AxumResponse {
    let n: usize = req
        .uri()
        .query()
        .and_then(|q| q.strip_prefix("bytes="))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let chunk = 64 * 1024;
    let stream = futures::stream::iter((0..n.div_ceil(chunk)).map(move |i| {
        let len = chunk.min(n - i * chunk);
        Ok::<Bytes, std::io::Error>(Bytes::from(vec![(i % 251) as u8; len]))
    }));
    AxumResponse::new(AxumBody::from_stream(stream))
}

async fn gated(State(st): State<Arc<UpstreamState>>) -> AxumResponse {
    let stream = futures::stream::unfold(0u8, move |step| {
        let st = st.clone();
        async move {
            match step {
                0 => Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from_static(b"first;")),
                    1,
                )),
                1 => {
                    st.gate.notified().await;
                    Some((Ok(Bytes::from_static(b"second")), 2))
                }
                _ => None,
            }
        }
    });
    AxumResponse::new(AxumBody::from_stream(stream))
}

async fn sse(State(st): State<Arc<UpstreamState>>) -> AxumResponse {
    let stream = futures::stream::unfold(0u8, move |step| {
        let st = st.clone();
        async move {
            match step {
                0 => Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from_static(b"data: one\n\n")),
                    1,
                )),
                1 => {
                    st.gate.notified().await;
                    Some((Ok(Bytes::from_static(b"data: two\n\n")), 2))
                }
                _ => None,
            }
        }
    });
    let mut r = AxumResponse::new(AxumBody::from_stream(stream));
    r.headers_mut()
        .insert("content-type", "text/event-stream".parse().unwrap());
    r
}

async fn ws(upgrade: WebSocketUpgrade) -> AxumResponse {
    upgrade.on_upgrade(|mut socket| async move {
        while let Some(Ok(msg)) = socket.recv().await {
            match msg {
                Message::Text(t) => {
                    let _ = socket
                        .send(Message::Text(format!("echo: {t}").into()))
                        .await;
                }
                Message::Binary(b) => {
                    let _ = socket.send(Message::Binary(b)).await;
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    })
}

/// Sets every cookie given as a `c` query value, as written.
async fn set_cookies_asked(req: AxumRequest) -> AxumResponse {
    let mut r = AxumResponse::new(AxumBody::from("ok"));
    for (k, v) in url::form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes()) {
        if k == "c" {
            r.headers_mut().append("set-cookie", v.parse().unwrap());
        }
    }
    r
}

async fn set_cookies() -> AxumResponse {
    let mut r = AxumResponse::new(AxumBody::from("ok"));
    let h = r.headers_mut();
    h.append("set-cookie", "app=1; Path=/".parse().unwrap());
    h.append(
        "set-cookie",
        "quark_gateway=forged; Path=/".parse().unwrap(),
    );
    h.append(
        "set-cookie",
        "__Host-quark_gateway=forged; Path=/; Secure"
            .parse()
            .unwrap(),
    );
    h.insert("connection", "x-upstream-hop".parse().unwrap());
    h.insert("x-upstream-hop", "1".parse().unwrap());
    h.insert("keep-alive", "timeout=5".parse().unwrap());
    r
}

/// The upstream test server: echo, streams both ways, SSE, WebSocket and cookies.
pub async fn upstream() -> TestUpstream {
    let state = Arc::new(UpstreamState::default());
    let app = Router::new()
        .route("/ws", route_get(ws))
        .route("/upload", post(upload))
        .route("/download", route_get(download))
        .route("/gated", route_get(gated))
        .route("/sse", route_get(sse))
        .route("/cookies", route_get(set_cookies))
        .route("/set-cookies", route_get(set_cookies_asked))
        .fallback(echo)
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestUpstream { addr, state }
}

/// An upstream that sends headers and part of the body, then drops the connection.
pub async fn dying_upstream() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nContent-Type: text/plain\r\n\r\npartial")
                    .await;
                let _ = s.flush().await;
                tokio::time::sleep(Duration::from_millis(50)).await;
                drop(s);
            });
        }
    });
    addr
}

/// A port nothing listens on.
pub async fn dead_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    port
}

pub struct Harness {
    pub gw: Gateway,
    pub routes: Arc<MemoryRoutes>,
    pub secrets: Arc<MemorySecrets>,
    pub identity: Arc<MemoryIdentity>,
    pub controls: Arc<MemoryControls>,
    pub private: SocketAddr,
    pub public: SocketAddr,
    pub upstream: TestUpstream,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

pub fn service_route(
    id: &str,
    name: &str,
    owner: &str,
    upstream: SocketAddr,
    access: Access,
) -> Route {
    Route {
        id: id.into(),
        name: name.into(),
        owner: owner.into(),
        published: false,
        access,
        expires_at: None,
        target: RouteTarget::Service {
            upstream: UpstreamAddr {
                host: upstream.ip().to_string(),
                port: upstream.port(),
            },
            state: ServiceState::Running,
        },
    }
}

pub async fn harness() -> Harness {
    harness_with(|_| {}).await
}

pub async fn harness_with(configure: impl FnOnce(&mut GatewayConfig)) -> Harness {
    let upstream = upstream().await;
    let routes = Arc::new(MemoryRoutes::new());
    let secrets = Arc::new(MemorySecrets::new());
    let identity = Arc::new(MemoryIdentity::new());
    let controls = Arc::new(MemoryControls::new());
    for u in ["ada", "grace", "linus"] {
        identity.add_user(u);
    }
    let mut cfg = GatewayConfig::new(BASE_URL, SECRET);
    cfg.forward.idle_timeout = Duration::from_secs(5);
    cfg.access_cache_ttl = Duration::ZERO;
    configure(&mut cfg);
    let gw = Gateway::new(
        cfg,
        routes.clone(),
        secrets.clone(),
        identity.clone(),
        controls.clone(),
    )
    .unwrap();
    let private_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let private = private_l.local_addr().unwrap();
    let public = public_l.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let stopped = futures::future::FutureExt::shared(async move {
        let _ = stopped.await;
    });
    let (g1, g2) = (gw.clone(), gw.clone());
    let (s1, s2) = (stopped.clone(), stopped);
    tokio::spawn(async move { g1.serve(private_l, Listener::private(), s1).await });
    tokio::spawn(async move { g2.serve(public_l, Listener::public(), s2).await });
    Harness {
        gw,
        routes,
        secrets,
        identity,
        controls,
        private,
        public,
        upstream,
        stop: Some(stop),
    }
}

/// Sends one request on a fresh connection, upgrades allowed.
pub async fn send(addr: SocketAddr, req: Request<GatewayBody>) -> Response<Incoming> {
    let stream = TcpStream::connect(addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    sender.send_request(req).await.unwrap()
}

pub fn body(b: impl Into<Bytes>) -> GatewayBody {
    http_body_util::Full::new(b.into())
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub fn get(host: &str, path: &str) -> http::request::Builder {
    Request::builder()
        .method("GET")
        .uri(path)
        .header("host", host)
}

pub fn html(b: http::request::Builder) -> http::request::Builder {
    b.header("accept", "text/html,application/xhtml+xml")
}

pub async fn text(resp: Response<Incoming>) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub async fn json(resp: Response<Incoming>) -> serde_json::Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&bytes)))
}

pub fn location(resp: &Response<Incoming>) -> String {
    resp.headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

/// `name=value` of the first `Set-Cookie`, for sending back.
pub fn cookie(headers: &HeaderMap) -> String {
    headers
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
        .unwrap_or_default()
}

/// The echo upstream's view of the request headers.
pub fn echoed_header(echo: &serde_json::Value, name: &str) -> Option<String> {
    echo["headers"][name].as_array().map(|v| {
        v.iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    })
}
