//! The forwarding core: one request in, one response out, streamed both ways.
//!
//! [`Forwarder::forward`] is what the gateway proxies services with, and what the server uses to
//! put other HTTP backends (the embedded Grafana) behind its own routes. It does not assume it is
//! called from the gateway's router: everything it needs comes in its arguments.
//!
//! What it does to every request:
//!
//! - Bodies stream in both directions without buffering. A response body that sends nothing for
//!   the idle timeout is cut off; one that keeps sending runs as long as it likes.
//! - `Upgrade` requests (WebSocket and others) are passed through: when the upstream answers
//!   101, the two connections are joined byte for byte until either side closes or both go quiet
//!   for the upgrade idle timeout.
//! - Hop-by-hop headers are dropped both ways, including any named in `Connection`.
//! - `X-Forwarded-For`, `-Proto` and `-Host` are set from [`ClientInfo`]; incoming copies and
//!   `Forwarded` are replaced, never trusted blindly.
//! - Headers and cookies the caller names are removed before forwarding, and headers the caller
//!   sets are added after, so a client can never supply them itself.
//! - The upstream is spoken to in HTTP/1.1 over a pool of kept-alive connections.

use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Request, Response, StatusCode, Uri, Version};
use http_body::Body;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::body::{BoxError, GatewayBody, IdleTimeoutBody, boxed, empty};

/// Timeouts and pool sizes of a [`Forwarder`].
#[derive(Clone, Debug)]
pub struct ForwarderConfig {
    /// How long to wait for a TCP connection to the upstream.
    pub connect_timeout: Duration,
    /// How long the upstream may be silent: before the response headers, and between two
    /// pieces of a response body.
    pub idle_timeout: Duration,
    /// How long an upgraded connection (a WebSocket) may carry nothing in either direction.
    pub upgrade_idle_timeout: Duration,
    /// How long an unused pooled connection is kept.
    pub pool_idle_timeout: Duration,
    /// Unused connections kept per upstream.
    pub pool_max_idle_per_host: usize,
}

impl Default for ForwarderConfig {
    fn default() -> Self {
        ForwarderConfig {
            connect_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(300),
            upgrade_idle_timeout: Duration::from_secs(3600),
            pool_idle_timeout: Duration::from_secs(90),
            pool_max_idle_per_host: 32,
        }
    }
}

/// What to do with the request path on the way to the upstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathMode {
    /// Send the path as it came.
    Keep,
    /// Remove this prefix (like `/grafana`) when the path starts with it. A path that is exactly
    /// the prefix becomes `/`.
    StripPrefix(String),
}

/// Where to forward to. Only plain HTTP: upstreams live inside the cluster or on localhost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub host: String,
    pub port: u16,
    pub path: PathMode,
}

impl Upstream {
    /// `http://host:port`, path kept.
    pub fn http(host: impl Into<String>, port: u16) -> Upstream {
        Upstream {
            host: host.into(),
            port,
            path: PathMode::Keep,
        }
    }

    /// The same upstream, removing `prefix` from paths.
    #[must_use]
    pub fn strip_prefix(mut self, prefix: impl Into<String>) -> Upstream {
        self.path = PathMode::StripPrefix(prefix.into());
        self
    }
}

/// Who sent the request, for the `X-Forwarded-*` headers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientInfo {
    /// The client's address, as best known.
    pub ip: IpAddr,
    /// The full `X-Forwarded-For` value to send: earlier hops that are trusted, then `ip`.
    pub forwarded_for: String,
    /// `http` or `https`: how the client reached us.
    pub proto: &'static str,
    /// The `Host` the client asked for, port included.
    pub host: String,
}

impl ClientInfo {
    /// A client that reached us directly.
    pub fn direct(ip: IpAddr, proto: &'static str, host: impl Into<String>) -> ClientInfo {
        ClientInfo {
            ip,
            forwarded_for: ip.to_string(),
            proto,
            host: host.into(),
        }
    }
}

/// What to change about a request and its response besides the standard hygiene.
#[derive(Clone, Debug, Default)]
pub struct ForwardOptions {
    /// Headers removed from the request.
    pub remove_headers: Vec<HeaderName>,
    /// Request headers removed when their name starts with one of these (lowercase), like
    /// `x-quark-`.
    pub remove_header_prefixes: Vec<String>,
    /// Cookies removed from the request's `Cookie` header by name. Other cookies stay.
    pub remove_cookies: Vec<String>,
    /// Headers set on the request after everything is removed, replacing any of the same name.
    pub set_headers: HeaderMap,
    /// `Set-Cookie` headers from the upstream for these cookie names are dropped, so a backend
    /// can never overwrite the caller's own cookies.
    pub protect_cookies: Vec<String>,
    /// Cookies whose names start with one of these are removed from the request, and the
    /// upstream's `Set-Cookie` headers for such names are dropped, like `quark_` for every
    /// cookie of Quark's own.
    pub cookie_prefixes: Vec<String>,
}

/// Why forwarding failed before a response could be returned.
#[derive(Debug, thiserror::Error)]
pub enum ForwardError {
    /// The upstream refused or did not accept the connection in time.
    #[error("could not connect to the upstream: {0}")]
    Connect(String),
    /// The upstream accepted the request but sent no response headers within the idle timeout.
    #[error("the upstream did not answer within {0:?}")]
    Timeout(Duration),
    /// The upstream broke the connection or answered with something that is not HTTP.
    #[error("the upstream failed: {0}")]
    Upstream(String),
    /// The request cannot be forwarded as it is, like a path that does not make a URI.
    #[error("the request could not be forwarded: {0}")]
    BadRequest(String),
}

/// Forwards requests to HTTP upstreams over pooled connections. Cheap to clone; share one.
#[derive(Clone)]
pub struct Forwarder {
    client: Client<HttpConnector, GatewayBody>,
    config: Arc<ForwarderConfig>,
}

impl std::fmt::Debug for Forwarder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forwarder")
            .field("config", &self.config)
            .finish()
    }
}

/// Headers that describe one connection, not the message, and never cross a proxy.
const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

fn connection_tokens(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect()
}

/// The `Upgrade` value when the message asks to switch protocols, as `Connection: upgrade` with
/// an `Upgrade` header.
fn upgrade_of(headers: &HeaderMap) -> Option<HeaderValue> {
    let wants = connection_tokens(headers).iter().any(|t| t == "upgrade");
    if wants {
        headers.get(header::UPGRADE).cloned()
    } else {
        None
    }
}

/// Removes hop-by-hop headers, and any header `Connection` names.
pub fn strip_hop_by_hop(headers: &mut HeaderMap) {
    for name in connection_tokens(headers) {
        // `Connection` may name a header we must keep for the message to make sense; it never
        // names one of the end-to-end headers below in a well-behaved client, and if it does,
        // removing it is what the sender asked for.
        if let Ok(n) = HeaderName::from_bytes(name.as_bytes()) {
            headers.remove(n);
        }
    }
    for name in HOP_BY_HOP {
        headers.remove(name);
    }
}

/// The `Cookie` headers without the named cookies; `None` when nothing is left.
pub fn without_cookies(headers: &HeaderMap, names: &[String]) -> Option<HeaderValue> {
    without_cookies_matching(headers, names, &[])
}

/// The `Cookie` headers without the named cookies and those whose names start with one of
/// `prefixes`; `None` when nothing is left.
pub fn without_cookies_matching(
    headers: &HeaderMap,
    names: &[String],
    prefixes: &[String],
) -> Option<HeaderValue> {
    let mut kept: Vec<&str> = Vec::new();
    for v in headers.get_all(header::COOKIE) {
        let Ok(v) = v.to_str() else { continue };
        for pair in v.split(';') {
            let pair = pair.trim();
            if pair.is_empty() {
                continue;
            }
            let name = pair.split('=').next().unwrap_or("").trim();
            if !names.iter().any(|n| n == name)
                && !prefixes.iter().any(|p| name.starts_with(p.as_str()))
            {
                kept.push(pair);
            }
        }
    }
    if kept.is_empty() {
        None
    } else {
        HeaderValue::from_str(&kept.join("; ")).ok()
    }
}

/// The name a browser sends a `Set-Cookie` back under. A cookie without a name comes back as
/// its bare value, so `=quark_session=x` returns as the cookie `quark_session`: such a header is
/// named by the start of its value. Bytes outside ASCII never make a header unreadable here,
/// since a browser would still store its cookie.
fn set_cookie_name(v: &HeaderValue) -> String {
    let first = v
        .as_bytes()
        .split(|b| *b == b';')
        .next()
        .unwrap_or_default();
    let text = String::from_utf8_lossy(first);
    let (name, value) = match text.split_once('=') {
        Some((n, v)) => (n.trim(), v.trim()),
        None => (text.trim(), ""),
    };
    if !name.is_empty() {
        return name.to_string();
    }
    value.split('=').next().unwrap_or("").trim().to_string()
}

/// Whether an upstream's `Set-Cookie` may reach the client: not one of the protected names, and
/// not a name starting with a protected prefix.
fn set_cookie_allowed(v: &HeaderValue, names: &[String], prefixes: &[String]) -> bool {
    let name = set_cookie_name(v);
    !names.contains(&name) && !prefixes.iter().any(|p| name.starts_with(p.as_str()))
}

fn rewrite_path(path_and_query: &str, mode: &PathMode) -> String {
    match mode {
        PathMode::Keep => path_and_query.to_string(),
        PathMode::StripPrefix(prefix) => {
            let prefix = prefix.trim_end_matches('/');
            let (path, query) = match path_and_query.split_once('?') {
                Some((p, q)) => (p, Some(q)),
                None => (path_and_query, None),
            };
            let rest = match path.strip_prefix(prefix) {
                Some("") => "/",
                Some(rest) if rest.starts_with('/') => rest,
                // `/grafanax` does not start with the prefix `/grafana` as a path segment.
                _ => path,
            };
            match query {
                Some(q) => format!("{rest}?{q}"),
                None => rest.to_string(),
            }
        }
    }
}

impl Forwarder {
    pub fn new(config: ForwarderConfig) -> Forwarder {
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(config.connect_timeout));
        connector.set_nodelay(true);
        connector.enforce_http(true);
        let client = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(config.pool_idle_timeout)
            .pool_max_idle_per_host(config.pool_max_idle_per_host)
            .pool_timer(TokioTimer::new())
            .timer(TokioTimer::new())
            .build(connector);
        Forwarder {
            client,
            config: Arc::new(config),
        }
    }

    pub fn config(&self) -> &ForwarderConfig {
        &self.config
    }

    /// Forwards one request to `upstream` and returns its response, with the body still
    /// streaming. A 101 response means the connection was upgraded: the caller returns it to
    /// the client as it is, and the two sides are joined in the background.
    pub async fn forward<B>(
        &self,
        mut req: Request<B>,
        upstream: &Upstream,
        client: &ClientInfo,
        options: &ForwardOptions,
    ) -> Result<Response<GatewayBody>, ForwardError>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<BoxError>,
    {
        let upgrade = upgrade_of(req.headers());
        // Taken before the body is moved: the client's half of an upgraded connection.
        let client_upgrade = upgrade.as_ref().map(|_| hyper::upgrade::on(&mut req));

        let (parts, body) = req.into_parts();
        let path_and_query = parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/");
        let path = rewrite_path(path_and_query, &upstream.path);
        let host = if upstream.host.contains(':') && !upstream.host.starts_with('[') {
            format!("[{}]", upstream.host)
        } else {
            upstream.host.clone()
        };
        let uri: Uri = format!("http://{host}:{}{path}", upstream.port)
            .parse()
            .map_err(|e| ForwardError::BadRequest(format!("{e}")))?;

        let mut headers = parts.headers;
        let original_host = headers.get(header::HOST).cloned();
        strip_hop_by_hop(&mut headers);
        for name in &options.remove_headers {
            headers.remove(name);
        }
        if !options.remove_header_prefixes.is_empty() {
            let doomed: Vec<HeaderName> = headers
                .keys()
                .filter(|k| {
                    options
                        .remove_header_prefixes
                        .iter()
                        .any(|p| k.as_str().starts_with(p.as_str()))
                })
                .cloned()
                .collect();
            for k in doomed {
                headers.remove(k);
            }
        }
        if !options.remove_cookies.is_empty() || !options.cookie_prefixes.is_empty() {
            let kept = without_cookies_matching(
                &headers,
                &options.remove_cookies,
                &options.cookie_prefixes,
            );
            headers.remove(header::COOKIE);
            if let Some(v) = kept {
                headers.insert(header::COOKIE, v);
            }
        }
        for name in [
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-proto",
            "x-forwarded-host",
        ] {
            headers.remove(name);
        }
        let set = |headers: &mut HeaderMap, name: &'static str, value: &str| {
            if let Ok(v) = HeaderValue::from_str(value) {
                headers.insert(HeaderName::from_static(name), v);
            }
        };
        set(&mut headers, "x-forwarded-for", &client.forwarded_for);
        set(&mut headers, "x-forwarded-proto", client.proto);
        set(&mut headers, "x-forwarded-host", &client.host);
        // HTTP/2 clients send no Host header; the upstream still needs one, and the original
        // name, not the upstream's, so it builds links that work for the client.
        match original_host {
            Some(h) => {
                headers.insert(header::HOST, h);
            }
            None => set(&mut headers, "host", &client.host),
        }
        if let Some(proto) = &upgrade {
            headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
            headers.insert(header::UPGRADE, proto.clone());
        }
        for (name, value) in &options.set_headers {
            headers.insert(name.clone(), value.clone());
        }

        let mut out = Request::builder()
            .method(parts.method)
            .uri(uri)
            .version(Version::HTTP_11)
            .body(boxed(body))
            .map_err(|e| ForwardError::BadRequest(e.to_string()))?;
        *out.headers_mut() = headers;

        let idle = self.config.idle_timeout;
        let mut resp = match tokio::time::timeout(idle, self.client.request(out)).await {
            Err(_) => return Err(ForwardError::Timeout(idle)),
            Ok(Err(e)) => {
                return Err(if e.is_connect() {
                    ForwardError::Connect(error_chain(&e))
                } else {
                    ForwardError::Upstream(error_chain(&e))
                });
            }
            Ok(Ok(r)) => r,
        };

        let switching = resp.status() == StatusCode::SWITCHING_PROTOCOLS;
        let upstream_upgrade_proto = if switching {
            resp.headers().get(header::UPGRADE).cloned()
        } else {
            None
        };
        strip_hop_by_hop(resp.headers_mut());
        if !options.protect_cookies.is_empty() || !options.cookie_prefixes.is_empty() {
            let kept: Vec<HeaderValue> = resp
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .filter(|v| {
                    set_cookie_allowed(v, &options.protect_cookies, &options.cookie_prefixes)
                })
                .cloned()
                .collect();
            resp.headers_mut().remove(header::SET_COOKIE);
            for v in kept {
                resp.headers_mut().append(header::SET_COOKIE, v);
            }
        }

        if switching {
            let (Some(client_upgrade), Some(proto)) = (client_upgrade, upstream_upgrade_proto)
            else {
                // A 101 nobody asked for cannot be honoured.
                return Err(ForwardError::Upstream(
                    "the upstream switched protocols without being asked to".into(),
                ));
            };
            let upstream_upgrade = hyper::upgrade::on(&mut resp);
            let idle = self.config.upgrade_idle_timeout;
            tokio::spawn(async move {
                let (client_io, upstream_io) =
                    match tokio::try_join!(client_upgrade, upstream_upgrade) {
                        Ok(pair) => pair,
                        Err(e) => {
                            tracing::debug!("an upgraded connection did not complete: {e}");
                            return;
                        }
                    };
                if let Err(e) =
                    join_upgraded(TokioIo::new(client_io), TokioIo::new(upstream_io), idle).await
                {
                    tracing::debug!("an upgraded connection ended: {e}");
                }
            });
            let (mut parts, _) = resp.into_parts();
            parts
                .headers
                .insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
            parts.headers.insert(header::UPGRADE, proto);
            return Ok(Response::from_parts(parts, empty()));
        }

        let (parts, body) = resp.into_parts();
        Ok(Response::from_parts(
            parts,
            boxed(IdleTimeoutBody::new(body, idle)),
        ))
    }
}

fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s
}

pin_project_lite::pin_project! {
    /// Notes the time of the last byte read, so a watchdog can end a quiet connection.
    struct Activity<T> {
        #[pin]
        io: T,
        last: Arc<AtomicU64>,
        origin: tokio::time::Instant,
    }
}

impl<T: AsyncRead> AsyncRead for Activity<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.project();
        let before = buf.filled().len();
        let r = this.io.poll_read(cx, buf);
        if matches!(r, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            let ms = this.origin.elapsed().as_millis() as u64;
            this.last.store(ms, Ordering::Relaxed);
        }
        r
    }
}

impl<T: AsyncWrite> AsyncWrite for Activity<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.project().io.poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.project().io.poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.project().io.poll_shutdown(cx)
    }
}

/// Copies bytes both ways until one side closes, or nothing moves either way for `idle`.
async fn join_upgraded<A, B>(a: A, b: B, idle: Duration) -> io::Result<()>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let last = Arc::new(AtomicU64::new(0));
    let origin = tokio::time::Instant::now();
    let mut a = Activity {
        io: a,
        last: last.clone(),
        origin,
    };
    let mut b = Activity {
        io: b,
        last: last.clone(),
        origin,
    };
    let watchdog = async {
        loop {
            let quiet_since = origin + Duration::from_millis(last.load(Ordering::Relaxed));
            let deadline = quiet_since + idle;
            if tokio::time::Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep_until(deadline).await;
        }
    };
    tokio::select! {
        r = tokio::io::copy_bidirectional(&mut a, &mut b) => r.map(|_| ()),
        () = watchdog => Err(io::Error::new(io::ErrorKind::TimedOut, "the upgraded connection was idle too long")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_are_stripped_by_segment() {
        let m = PathMode::StripPrefix("/grafana".into());
        assert_eq!(rewrite_path("/grafana/d/x?orgId=1", &m), "/d/x?orgId=1");
        assert_eq!(rewrite_path("/grafana", &m), "/");
        assert_eq!(rewrite_path("/grafana?x=1", &m), "/?x=1");
        assert_eq!(rewrite_path("/grafanax/y", &m), "/grafanax/y");
        assert_eq!(rewrite_path("/other", &m), "/other");
        let slash = PathMode::StripPrefix("/grafana/".into());
        assert_eq!(rewrite_path("/grafana/api", &slash), "/api");
        assert_eq!(rewrite_path("/a?b", &PathMode::Keep), "/a?b");
    }

    #[test]
    fn hop_by_hop_headers_and_those_connection_names_go() {
        let mut h = HeaderMap::new();
        h.insert(
            "connection",
            HeaderValue::from_static("keep-alive, X-Secret-Hop"),
        );
        h.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        h.insert("x-secret-hop", HeaderValue::from_static("1"));
        h.insert("te", HeaderValue::from_static("trailers"));
        h.insert("x-end-to-end", HeaderValue::from_static("1"));
        strip_hop_by_hop(&mut h);
        assert_eq!(h.len(), 1);
        assert!(h.contains_key("x-end-to-end"));
    }

    #[test]
    fn only_named_cookies_are_removed() {
        let mut h = HeaderMap::new();
        h.append("cookie", HeaderValue::from_static("a=1; quark_gateway=xyz"));
        h.append("cookie", HeaderValue::from_static("b=2"));
        let kept = without_cookies(&h, &["quark_gateway".to_string()]).unwrap();
        assert_eq!(kept, "a=1; b=2");
        let mut only = HeaderMap::new();
        only.insert("cookie", HeaderValue::from_static("quark_gateway=xyz"));
        assert!(without_cookies(&only, &["quark_gateway".to_string()]).is_none());
    }

    #[test]
    fn a_set_cookie_is_judged_by_the_name_a_browser_sends_back() {
        let names = ["quark_gateway".to_string()];
        let prefixes = ["quark_".to_string(), "__Host-quark_".to_string()];
        let allowed =
            |v: &[u8]| set_cookie_allowed(&HeaderValue::from_bytes(v).unwrap(), &names, &prefixes);
        for kept in [
            &b"app=1; Path=/"[..],
            b"theme=quark_dark",
            b"=plain",
            b"session",
        ] {
            assert!(allowed(kept), "{}", String::from_utf8_lossy(kept));
        }
        for dropped in [
            &b"quark_session=evil; Domain=example.com"[..],
            b"  quark_csrf = x",
            b"__Host-quark_session=x; Secure; Path=/",
            b"quark_gateway=x",
            // Without a name, a browser sends the value alone: `quark_session=evil`.
            b"=quark_session=evil",
            b" = quark_session=evil; Path=/app",
            b"quark_session",
            // Bytes outside ASCII do not hide a name.
            b"quark_session=\xc3\xa9vil",
            b"=quark_session=\xff",
        ] {
            assert!(!allowed(dropped), "{}", String::from_utf8_lossy(dropped));
        }
    }

    #[test]
    fn upgrades_need_both_headers() {
        let mut h = HeaderMap::new();
        h.insert("upgrade", HeaderValue::from_static("websocket"));
        assert!(upgrade_of(&h).is_none());
        h.insert(
            "connection",
            HeaderValue::from_static("keep-alive, Upgrade"),
        );
        assert_eq!(upgrade_of(&h).unwrap(), "websocket");
    }
}
