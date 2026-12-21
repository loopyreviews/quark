//! What wraps every request: its id, its access log line, cookies set on the side, the body limit,
//! panics turned into `internal` errors, and the answers for routes and methods that do not exist.

use std::any::Any;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::{ConnectInfo, OriginalUri, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use quark_model::ApiError;

use crate::error::{AppError, REQUEST_ID};
use crate::state::AppState;

/// The largest request body the API reads, unless a route says otherwise.
pub const BODY_LIMIT: usize = 1024 * 1024;

/// The header carrying the request id, both ways.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// What a request carries alongside it, shared by the middleware and the handlers.
#[derive(Debug)]
pub struct RequestCtx {
    pub id: String,
    /// The peer's address, when the server knows it.
    pub ip: Option<String>,
    /// Who the request turned out to be from, for the access log.
    actor: Mutex<Option<String>>,
    /// Cookies to set on the response, whatever the handler answers (a refreshed session, or the
    /// removal of one that no longer works).
    cookies: Mutex<Vec<HeaderValue>>,
}

impl RequestCtx {
    pub fn set_actor(&self, actor: &str) {
        *self.actor.lock().unwrap_or_else(|e| e.into_inner()) = Some(actor.to_string());
    }

    pub fn add_cookie(&self, cookie: HeaderValue) {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(cookie);
    }
}

/// Gives the request an id, logs one line when it is answered, and adds the side cookies.
pub async fn request_context(mut req: Request, next: Next) -> Response {
    let id = incoming_id(req.headers()).unwrap_or_else(new_request_id);
    let ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip().to_string());
    let ctx = Arc::new(RequestCtx {
        id: id.clone(),
        ip,
        actor: Mutex::new(None),
        cookies: Mutex::new(Vec::new()),
    });
    req.extensions_mut().insert(ctx.clone());

    let method = req.method().clone();
    let path = loggable_path(req.uri());
    let started = Instant::now();
    let mut resp = REQUEST_ID.scope(id.clone(), next.run(req)).await;

    if let Ok(v) = HeaderValue::from_str(&id) {
        resp.headers_mut().insert(REQUEST_ID_HEADER, v);
    }
    for cookie in ctx
        .cookies
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain(..)
    {
        resp.headers_mut().append(header::SET_COOKIE, cookie);
    }

    let actor = ctx
        .actor
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| "-".into());
    tracing::info!(
        target: "quark::access",
        request_id = %id,
        method = %method,
        path = %path,
        status = resp.status().as_u16(),
        ms = started.elapsed().as_millis() as u64,
        actor = %actor,
        ip = ctx.ip.as_deref().unwrap_or("-"),
    );
    resp
}

/// Accepts a caller's request id when it is short and plain, so ids can be followed across
/// systems without letting anyone write arbitrary text into the logs.
fn incoming_id(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(REQUEST_ID_HEADER)?.to_str().ok()?.trim();
    let ok = !v.is_empty()
        && v.len() <= 64
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    ok.then(|| v.to_string())
}

fn new_request_id() -> String {
    hex::encode(rand::random::<[u8; 8]>())
}

/// The path for the log, without the query (it can carry cursors and filters people typed) and
/// with the secrets that travel in paths blanked: invite tokens.
pub fn loggable_path(uri: &Uri) -> String {
    let path = uri.path();
    for prefix in ["/api/v1/auth/invites/", "/invite/"] {
        if let Some(rest) = path.strip_prefix(prefix)
            && !rest.is_empty()
            && rest != "accept"
        {
            return format!("{prefix}[redacted]");
        }
    }
    path.to_string()
}

/// Turns a panic in a handler into an `internal` error in the usual envelope. The panic message
/// goes to the log with the request id, never to the client.
pub fn panic_response(payload: Box<dyn Any + Send + 'static>) -> Response {
    let message = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".into());
    AppError::internal(anyhow::anyhow!("handler panicked: {message}")).into_response()
}

/// The answer for a route under the API that does not exist.
///
/// Takes the original URI because under a nested router `Uri` has lost its prefix.
pub async fn no_route(
    State(state): State<AppState>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> AppError {
    nothing_serves(&state, &method, uri.path())
}

/// The answer for a path nothing serves. A path that belongs to a module this server runs
/// without is `not_configured`, so the caller learns the feature is off rather than suspecting
/// the address; any other path is `not_found`.
pub fn nothing_serves(state: &AppState, method: &Method, path: &str) -> AppError {
    if let Some((slot, offers)) = crate::ext::slot_of(path)
        && !state.has_module(slot)
    {
        return ApiError::not_configured(format!("This server does not offer {offers}."))
            .hint(
                "quark version lists what this server offers. Whoever runs the server switches \
                 its parts on in its configuration.",
            )
            .into();
    }
    ApiError::not_found(format!("route {method} {path}"))
        .hint("The routes are listed in docs/api.md.")
        .into()
}

/// The answer for a route that exists but not with this method.
pub async fn wrong_method(method: Method, OriginalUri(uri): OriginalUri) -> AppError {
    AppError::from(
        ApiError::invalid(format!("{} does not take {method}.", uri.path()))
            .hint("The routes and their methods are listed in docs/api.md."),
    )
    .with_status(StatusCode::METHOD_NOT_ALLOWED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_tokens_stay_out_of_the_log() {
        let p = |s: &str| loggable_path(&s.parse::<Uri>().unwrap());
        assert_eq!(
            p("/api/v1/auth/invites/abc?x=1"),
            "/api/v1/auth/invites/[redacted]"
        );
        assert_eq!(
            p("/api/v1/auth/invites/accept"),
            "/api/v1/auth/invites/accept"
        );
        assert_eq!(p("/invite/abc"), "/invite/[redacted]");
        assert_eq!(p("/api/v1/users?cursor=x"), "/api/v1/users");
    }

    #[test]
    fn only_plain_request_ids_are_taken() {
        let mut h = HeaderMap::new();
        h.insert(REQUEST_ID_HEADER, HeaderValue::from_static("abc-123_x.y"));
        assert_eq!(incoming_id(&h).as_deref(), Some("abc-123_x.y"));
        h.insert(REQUEST_ID_HEADER, HeaderValue::from_static("has space"));
        assert_eq!(incoming_id(&h), None);
        h.insert(
            REQUEST_ID_HEADER,
            HeaderValue::from_str(&"a".repeat(65)).unwrap(),
        );
        assert_eq!(incoming_id(&h), None);
        assert_eq!(new_request_id().len(), 16);
    }
}
