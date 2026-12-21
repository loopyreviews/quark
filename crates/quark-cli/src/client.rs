//! The HTTP client of the Quark API.
//!
//! Every request carries a `User-Agent` with the version, the bearer token, and `X-Quark-Agent`
//! when a coding agent runs the command. Requests that create something carry an
//! `Idempotency-Key` that stays the same across this command's own retries, so a retry can never
//! create a second job. Transient failures are retried with capped, jittered backoff: errors the
//! server marks `retryable`, 429 with `Retry-After`, 502/503/504, and connection failures.
//! Everything else is returned at once. When a write was sent and no answer came back, the
//! outcome is unknown, and the error says so (exit 4) with the key to finish it safely.

use std::time::Duration;

use quark_model::{ApiError, ErrorBody, ErrorCode};
use reqwest::Method;
use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::Value;

use crate::error::{CliError, Result, code};

/// The `User-Agent` of every request: `quark/<version> (<os>; <arch>)`.
pub fn user_agent() -> String {
    format!(
        "quark/{} ({}; {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// How transient failures are retried.
#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    /// Retries after the first attempt.
    pub retries: u32,
    /// The wait before the first retry; it doubles each time.
    pub base: Duration,
    /// The longest wait between two attempts.
    pub cap: Duration,
    /// The longest `Retry-After` the command waits for by itself.
    pub max_retry_after: Duration,
}

impl RetryPolicy {
    /// From `QUARK_RETRIES` (default 3) and `QUARK_RETRY_BASE_MS` (default 500).
    pub fn from_env() -> RetryPolicy {
        let retries = env_u64("QUARK_RETRIES")
            .map(|n| n.min(20) as u32)
            .unwrap_or(3);
        let base = env_u64("QUARK_RETRY_BASE_MS")
            .map(Duration::from_millis)
            .unwrap_or(Duration::from_millis(500));
        RetryPolicy {
            retries,
            base,
            cap: Duration::from_secs(8).max(base),
            max_retry_after: Duration::from_secs(120),
        }
    }

    /// The wait before retry number `n` (1-based): exponential, capped, with ±20% jitter so many
    /// clients do not retry in step.
    pub fn delay(&self, n: u32) -> Duration {
        let exp = self
            .base
            .saturating_mul(1u32 << (n.saturating_sub(1)).min(16));
        let d = exp.min(self.cap);
        let jitter: f64 = 0.8 + rand::random::<f64>() * 0.4;
        d.mul_f64(jitter)
    }
}

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}

/// A request body.
#[derive(Clone, Debug)]
pub enum Body {
    None,
    Json(Value),
    Raw(Vec<u8>, String),
}

/// One API call, before it is sent.
#[derive(Clone, Debug)]
pub struct Call {
    pub method: Method,
    /// A route under `/api/v1` (`/jobs`), or an absolute path (`/healthz`, `/v2/`).
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Body,
    /// Sent as `Idempotency-Key`. Set on every call that creates something.
    pub idempotency_key: Option<String>,
    /// Extra headers, like a session cookie.
    pub headers: Vec<(String, String)>,
    /// What the call does, for the "outcome unknown" message: `create the job`.
    pub action: Option<String>,
    /// Never sent twice once it reached the server, even on a 503: a test email that failed
    /// fails the same way again, and each attempt is one more message.
    pub once: bool,
}

impl Call {
    pub fn new(method: Method, path: impl Into<String>) -> Call {
        Call {
            method,
            path: path.into(),
            query: Vec::new(),
            body: Body::None,
            idempotency_key: None,
            headers: Vec::new(),
            action: None,
            once: false,
        }
    }

    pub fn get(path: impl Into<String>) -> Call {
        Call::new(Method::GET, path)
    }

    pub fn post(path: impl Into<String>) -> Call {
        Call::new(Method::POST, path)
    }

    pub fn query(mut self, k: &str, v: impl ToString) -> Call {
        self.query.push((k.to_string(), v.to_string()));
        self
    }

    pub fn query_opt(self, k: &str, v: Option<impl ToString>) -> Call {
        match v {
            Some(v) => self.query(k, v),
            None => self,
        }
    }

    pub fn flag(self, k: &str, on: bool) -> Call {
        if on { self.query(k, "true") } else { self }
    }

    pub fn json(mut self, v: Value) -> Call {
        self.body = Body::Json(v);
        self
    }

    /// A body of raw bytes, sent with `content_type`.
    pub fn raw(mut self, bytes: Vec<u8>, content_type: &str) -> Call {
        self.body = Body::Raw(bytes, content_type.to_string());
        self
    }

    pub fn key(mut self, key: Option<String>) -> Call {
        self.idempotency_key = key;
        self
    }

    pub fn header(mut self, k: &str, v: impl Into<String>) -> Call {
        self.headers.push((k.to_string(), v.into()));
        self
    }

    pub fn action(mut self, what: impl Into<String>) -> Call {
        self.action = Some(what.into());
        self
    }

    /// Not retried once the server has it. See [`Call::once`].
    pub fn once(mut self) -> Call {
        self.once = true;
        self
    }

    /// The method may be sent twice without changing the result.
    fn repeatable(&self) -> bool {
        self.idempotency_key.is_some()
            || matches!(
                self.method,
                Method::GET | Method::HEAD | Method::PUT | Method::DELETE | Method::PATCH
            )
    }

    fn is_write(&self) -> bool {
        !matches!(self.method, Method::GET | Method::HEAD)
    }
}

/// A successful answer.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    /// The body as JSON: `null` for an empty body, a string for a non-JSON one.
    pub fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&self.body).to_string()))
    }
}

/// A client bound to one server and one credential.
#[derive(Clone)]
pub struct Client {
    http: Http,
    /// The server's base address, without a trailing slash.
    pub base: String,
    token: Option<String>,
    agent: Option<String>,
    pub retry: RetryPolicy,
    /// Per-request timeout of ordinary calls. Streams have none.
    pub timeout: Duration,
}

/// Installs the ring crypto provider for rustls once. The workspace builds reqwest without a
/// bundled provider so release images need no aws-lc toolchain.
///
/// rustls 0.23.48 marks the ring provider deprecated because ring has no post-quantum key
/// exchange. The workspace chose ring deliberately (no aws-lc, no OpenSSL), so the warning is
/// acknowledged here rather than switched off crate-wide.
#[allow(deprecated)]
pub fn install_crypto() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// The shared HTTP client: no overall timeout (set per request), a connect timeout, our agent.
pub fn http_client() -> Result<Http> {
    install_crypto();
    Http::builder()
        .user_agent(user_agent())
        .connect_timeout(Duration::from_secs(10))
        .timeout(None::<Duration>)
        .build()
        .map_err(|e| CliError::local(format!("Could not set up the HTTP client: {e}.")))
}

impl Client {
    pub fn new(base: &str, token: Option<String>, agent: Option<String>) -> Result<Client> {
        let timeout = env_u64("QUARK_REQUEST_TIMEOUT")
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(60));
        Ok(Client {
            http: http_client()?,
            base: base.trim_end_matches('/').to_string(),
            token,
            agent,
            retry: RetryPolicy::from_env(),
            timeout,
        })
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    pub fn http(&self) -> &Http {
        &self.http
    }

    /// The full URL of a route: `/jobs` is under `/api/v1`; paths that already name a prefix
    /// (`/api/`, `/v2/`, `/healthz`, `/readyz`, `/grafana/`) are used as they are.
    pub fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            return path.to_string();
        }
        let path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        // Routes outside the API: the registry, health checks, Grafana, and the server's own
        // Prometheus endpoint (exactly /metrics: /metrics/query is an API route).
        let absolute = ["/api/", "/v2/", "/healthz", "/readyz", "/grafana/"]
            .iter()
            .any(|p| path.starts_with(p) || path == p.trim_end_matches('/'))
            || path == "/metrics"
            || path.starts_with("/metrics?");
        if absolute {
            format!("{}{path}", self.base)
        } else {
            format!("{}{}{path}", self.base, quark_model::API_PREFIX)
        }
    }

    fn builder(&self, call: &Call, timeout: Option<Duration>) -> RequestBuilder {
        let mut rb = self.http.request(call.method.clone(), self.url(&call.path));
        if !call.query.is_empty() {
            rb = rb.query(&call.query);
        }
        if let Some(t) = timeout {
            rb = rb.timeout(t);
        }
        rb = rb.header("Accept", "application/json");
        if let Some(token) = &self.token
            && !call.headers.iter().any(|(k, _)| {
                k.eq_ignore_ascii_case("authorization") || k.eq_ignore_ascii_case("cookie")
            })
        {
            rb = rb.bearer_auth(token);
        }
        if let Some(agent) = &self.agent
            && let Ok(v) = HeaderValue::from_str(agent)
        {
            rb = rb.header("X-Quark-Agent", v);
        }
        if let Some(key) = &call.idempotency_key {
            rb = rb.header("Idempotency-Key", key.as_str());
        }
        for (k, v) in &call.headers {
            rb = rb.header(k.as_str(), v.as_str());
        }
        match &call.body {
            Body::None => rb,
            Body::Json(v) => rb.json(v),
            Body::Raw(bytes, ct) => rb.header("Content-Type", ct.as_str()).body(bytes.clone()),
        }
    }

    /// Sends a call and returns the JSON answer.
    pub fn send(&self, call: Call) -> Result<Value> {
        self.send_reply(call).map(|r| r.json())
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.send(Call::get(path))
    }

    /// Sends a call, retrying what is safe to retry, and returns the whole answer.
    pub fn send_reply(&self, call: Call) -> Result<Reply> {
        let mut attempt: u32 = 0;
        let mut maybe_sent = false;
        loop {
            attempt += 1;
            let result = self.builder(&call, Some(self.timeout)).send();
            let retries_left = attempt <= self.retry.retries;
            match result {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let headers = resp.headers().clone();
                    let body = match resp.bytes() {
                        Ok(b) => b.to_vec(),
                        Err(e) => {
                            // The answer started and broke off: the server got the request.
                            maybe_sent = true;
                            if retries_left && call.repeatable() && !call.once {
                                std::thread::sleep(self.retry.delay(attempt));
                                continue;
                            }
                            return Err(self.lost(&call, maybe_sent, &e.to_string()));
                        }
                    };
                    if (200..300).contains(&status) {
                        return Ok(Reply {
                            status,
                            headers,
                            body,
                        });
                    }
                    let err = error_from(status, &headers, &body);
                    // A delete whose earlier attempt went unanswered and is now not found was done by
                    // that attempt.
                    if call.method == Method::DELETE && status == 404 && attempt > 1 {
                        return Ok(Reply {
                            status: 204,
                            headers,
                            body: Vec::new(),
                        });
                    }
                    if retries_left && !call.once && is_transient(status, &err) {
                        match retry_after(&headers) {
                            Some(wait) if wait > self.retry.max_retry_after => return Err(err),
                            Some(wait) => std::thread::sleep(wait),
                            None => std::thread::sleep(self.retry.delay(attempt)),
                        }
                        continue;
                    }
                    return Err(err);
                }
                Err(e) => {
                    // A failed connect never reached the server; anything later might have.
                    let sent = !e.is_connect();
                    maybe_sent |= sent;
                    if retries_left && (!sent || (call.repeatable() && !call.once)) {
                        std::thread::sleep(self.retry.delay(attempt));
                        continue;
                    }
                    return Err(self.lost(&call, maybe_sent, &describe(&e)));
                }
            }
        }
    }

    /// The error for a request that got no usable answer.
    fn lost(&self, call: &Call, maybe_sent: bool, cause: &str) -> CliError {
        if maybe_sent && call.is_write() {
            let what = call
                .action
                .clone()
                .unwrap_or_else(|| format!("{} {}", call.method, call.path));
            let mut e = CliError::client(
                code::OUTCOME_UNKNOWN,
                quark_model::exit::UNAVAILABLE,
                format!(
                    "The request to {what} was sent to {} but no answer came back ({cause}), so it is not known whether it took effect.",
                    self.base
                ),
            );
            e.retryable = true;
            e.hint = Some(match &call.idempotency_key {
                Some(key) => format!(
                    "Run the same command again with --idempotency-key {key}: the server returns what the first attempt did instead of doing it twice."
                ),
                None => "Check the current state before trying again.".to_string(),
            });
            e
        } else {
            CliError::unavailable(format!("Could not reach the Quark server at {} ({cause}).", self.base)).hint(
                "Check the address (quark context list, QUARK_SERVER) and that the server is up; quark doctor checks everything.",
            )
        }
    }

    /// Opens a streaming GET (logs, events). Only connection failures are retried, since nothing
    /// has been read yet; the stream itself has no timeout.
    pub fn stream(&self, call: Call) -> Result<Response> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.builder(&call, None).send() {
                Ok(resp) if resp.status().is_success() => return Ok(resp),
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let headers = resp.headers().clone();
                    let body = resp.bytes().map(|b| b.to_vec()).unwrap_or_default();
                    let err = error_from(status, &headers, &body);
                    if attempt <= self.retry.retries && is_transient(status, &err) {
                        std::thread::sleep(
                            retry_after(&headers)
                                .unwrap_or_else(|| self.retry.delay(attempt))
                                .min(self.retry.max_retry_after),
                        );
                        continue;
                    }
                    return Err(err);
                }
                Err(e) if attempt <= self.retry.retries => {
                    let _ = e;
                    std::thread::sleep(self.retry.delay(attempt));
                }
                Err(e) => return Err(self.lost(&call, false, &describe(&e))),
            }
        }
    }

    /// Fetches every page of a list route, or up to `limit` items, and returns one page-shaped
    /// value: `{"items": [...]}`, with `next_cursor` when items were left behind.
    pub fn list(
        &self,
        call: Call,
        limit: Option<usize>,
        start_cursor: Option<String>,
    ) -> Result<Value> {
        let mut items: Vec<Value> = Vec::new();
        let mut cursor = start_cursor;
        loop {
            let want = match limit {
                Some(l) => (l - items.len()).min(quark_model::PAGE_MAX as usize),
                None => quark_model::PAGE_MAX as usize,
            };
            let mut c = call.clone().query("limit", want);
            if let Some(cur) = &cursor {
                c = c.query("cursor", cur);
            }
            let page = self.send(c)?;
            let (page_items, next) = split_page(page)?;
            items.extend(page_items);
            cursor = next;
            let full = limit.is_some_and(|l| items.len() >= l);
            if cursor.is_none() || full {
                break;
            }
        }
        if let Some(l) = limit {
            items.truncate(l);
        }
        let mut out = serde_json::Map::new();
        out.insert("items".into(), Value::Array(items));
        if let Some(c) = cursor {
            out.insert("next_cursor".into(), Value::String(c));
        }
        Ok(Value::Object(out))
    }
}

fn split_page(v: Value) -> Result<(Vec<Value>, Option<String>)> {
    match v {
        Value::Object(mut o) => {
            let items = match o.remove("items") {
                Some(Value::Array(a)) => a,
                _ => {
                    return Err(CliError::unavailable(
                        "The server answered a list request with something that is not a page.",
                    ));
                }
            };
            let next = match o.remove("next_cursor") {
                Some(Value::String(s)) if !s.is_empty() => Some(s),
                _ => None,
            };
            Ok((items, next))
        }
        // Lists that never grow answer with a bare array.
        Value::Array(a) => Ok((a, None)),
        _ => Err(CliError::unavailable(
            "The server answered a list request with something that is not a page.",
        )),
    }
}

/// A short description of a transport failure.
fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "the request timed out".into()
    } else if e.is_connect() {
        let mut msg = "could not connect".to_string();
        let mut src: Option<&dyn std::error::Error> = std::error::Error::source(e);
        let mut last = None;
        while let Some(s) = src {
            last = Some(s.to_string());
            src = s.source();
        }
        if let Some(l) = last {
            msg.push_str(": ");
            msg.push_str(&l);
        }
        msg
    } else {
        let mut msg = e.to_string();
        if let Some(s) = std::error::Error::source(e) {
            msg = format!("{msg}: {s}");
        }
        msg
    }
}

/// True when the same request may succeed later unchanged. A quota answers 429 like a rate
/// limit does, but waiting a moment does not lift it, so it is not tried again.
pub fn is_transient(status: u16, err: &CliError) -> bool {
    if err.code == ErrorCode::QuotaExceeded.as_str() {
        return false;
    }
    err.retryable || matches!(status, 429 | 502 | 503 | 504)
}

/// `Retry-After` in seconds or as an HTTP date.
pub fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let v = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(secs) = v.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = chrono::DateTime::parse_from_rfc2822(v).ok()?;
    let secs = (at.with_timezone(&chrono::Utc) - chrono::Utc::now())
        .num_seconds()
        .max(0);
    Some(Duration::from_secs(secs as u64))
}

/// The error a failed response stands for: the server's own `{"error": ...}` when it sent one,
/// otherwise one made from the status.
pub fn error_from(status: u16, headers: &HeaderMap, body: &[u8]) -> CliError {
    let request_id = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let Ok(parsed) = serde_json::from_slice::<ErrorBody>(body) {
        let mut e = CliError::from(parsed.error);
        if e.request_id.is_none() {
            e.request_id = request_id;
        }
        if e.code == ErrorCode::Unauthenticated.as_str() && e.hint.is_none() {
            e.hint = Some("Sign in with quark auth login, or set QUARK_TOKEN.".into());
        }
        return e;
    }
    let code = match status {
        400 => ErrorCode::InvalidRequest,
        401 => ErrorCode::Unauthenticated,
        403 => ErrorCode::Forbidden,
        404 => ErrorCode::NotFound,
        409 => ErrorCode::Conflict,
        422 => ErrorCode::ValidationFailed,
        429 => ErrorCode::RateLimited,
        501 => ErrorCode::NotConfigured,
        502..=504 => ErrorCode::Unavailable,
        _ => ErrorCode::Internal,
    };
    let text = String::from_utf8_lossy(body);
    let snippet: String = text.trim().chars().take(200).collect();
    let mut e = CliError::from(ApiError::new(
        code,
        if snippet.is_empty() {
            format!("The server answered with status {status}.")
        } else {
            format!("The server answered with status {status}: {snippet}")
        },
    ));
    e.request_id = request_id;
    if code == ErrorCode::NotFound {
        e.hint = Some(
            "Check the server address: it may not be a Quark server, or it runs an older version."
                .into(),
        );
    }
    if code == ErrorCode::Unauthenticated {
        e.hint = Some("Sign in with quark auth login, or set QUARK_TOKEN.".into());
    }
    e
}

/// A fresh idempotency key: `quark-` and a random UUID.
pub fn new_idempotency_key() -> String {
    format!("quark-{}", uuid::Uuid::new_v4())
}

/// The key a creating command sends: the caller's, or a fresh one for this invocation.
pub fn idempotency_key(explicit: Option<&str>) -> Result<String> {
    match explicit {
        Some(k) => {
            let k = k.trim();
            if k.is_empty() || k.len() > 128 || k.chars().any(|c| c.is_control()) {
                return Err(CliError::usage(
                    "--idempotency-key must be 1 to 128 printable characters.",
                ));
            }
            Ok(k.to_string())
        }
        None => Ok(new_idempotency_key()),
    }
}

/// Percent-encodes one path segment.
pub fn seg(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_put_routes_under_the_api_prefix() {
        let c = Client::new("http://h:1/", None, None).unwrap();
        assert_eq!(c.url("/jobs"), "http://h:1/api/v1/jobs");
        assert_eq!(c.url("jobs"), "http://h:1/api/v1/jobs");
        assert_eq!(c.url("/healthz"), "http://h:1/healthz");
        assert_eq!(c.url("/metrics"), "http://h:1/metrics");
        assert_eq!(c.url("/metrics/query"), "http://h:1/api/v1/metrics/query");
        assert_eq!(c.url("/v2/"), "http://h:1/v2/");
        assert_eq!(c.url("/api/v1/info"), "http://h:1/api/v1/info");
    }

    #[test]
    fn delays_grow_and_cap() {
        let p = RetryPolicy {
            retries: 5,
            base: Duration::from_millis(100),
            cap: Duration::from_millis(500),
            max_retry_after: Duration::from_secs(1),
        };
        assert!(p.delay(1) <= Duration::from_millis(120));
        assert!(p.delay(10) <= Duration::from_millis(600));
        assert!(p.delay(10) >= Duration::from_millis(400));
    }

    #[test]
    fn errors_without_a_body_get_a_code_from_the_status() {
        let e = error_from(503, &HeaderMap::new(), b"");
        assert_eq!(e.code, "unavailable");
        assert!(e.retryable);
        let e = error_from(404, &HeaderMap::new(), b"<html>");
        assert_eq!(e.exit, quark_model::exit::NOT_FOUND);
    }

    #[test]
    fn server_errors_keep_their_fields() {
        let body = br#"{"error":{"code":"quota_exceeded","message":"Over.","hint":"Wait.","retryable":false}}"#;
        let mut h = HeaderMap::new();
        h.insert("x-request-id", HeaderValue::from_static("r-1"));
        let e = error_from(429, &h, body);
        assert_eq!(e.code, "quota_exceeded");
        assert_eq!(e.exit, 8);
        assert_eq!(e.hint.as_deref(), Some("Wait."));
        assert_eq!(e.request_id.as_deref(), Some("r-1"));
    }

    #[test]
    fn a_rate_limit_is_waited_out_and_a_quota_is_not() {
        let h = HeaderMap::new();
        let limited = error_from(
            429,
            &h,
            br#"{"error":{"code":"rate_limited","message":"Slow down.","retryable":true}}"#,
        );
        assert!(is_transient(429, &limited));
        assert!(is_transient(429, &error_from(429, &h, b"")));
        let quota = error_from(
            429,
            &h,
            br#"{"error":{"code":"quota_exceeded","message":"Over.","retryable":false}}"#,
        );
        assert!(!is_transient(429, &quota));
        assert!(is_transient(503, &error_from(503, &h, b"")));
        assert!(!is_transient(422, &error_from(422, &h, b"")));
    }

    #[test]
    fn retry_after_reads_seconds() {
        let mut h = HeaderMap::new();
        h.insert("retry-after", HeaderValue::from_static("7"));
        assert_eq!(retry_after(&h), Some(Duration::from_secs(7)));
    }

    #[test]
    fn idempotency_keys() {
        assert!(idempotency_key(None).unwrap().starts_with("quark-"));
        assert_eq!(idempotency_key(Some(" k1 ")).unwrap(), "k1");
        assert!(idempotency_key(Some("")).is_err());
        assert!(idempotency_key(Some(&"x".repeat(129))).is_err());
    }
}
