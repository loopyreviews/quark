//! What wraps every request: its id, its access log line, cookies set on the side, the body limit,
//! an early answer that still reaches a client in the middle of sending, panics turned into
//! `internal` errors, and the answers for routes and methods that do not exist.

use std::any::Any;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, OriginalUri, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use http_body::{Body as _, Frame, SizeHint};
use quark_model::ApiError;

use crate::error::{AppError, REQUEST_ID};
use crate::state::AppState;

/// The largest request body the API reads, unless a route says otherwise.
pub const BODY_LIMIT: usize = 1024 * 1024;

/// How much of a refused request's body is read and thrown away so that its sender hears the
/// answer, and for how long. Past either, the connection closes as it would have.
const SPARE_BYTES: usize = 8 * 1024 * 1024;
const SPARE_TIME: Duration = Duration::from_secs(2);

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

/// A request body and whether it has been read to its end.
struct Reading {
    body: Body,
    over: bool,
}

impl Reading {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        if self.over {
            return Poll::Ready(None);
        }
        let frame = ready!(Pin::new(&mut self.body).poll_frame(cx));
        self.over = !matches!(frame, Some(Ok(_)));
        Poll::Ready(frame)
    }
}

/// The body a handler is given: the request's own, which the middleware keeps hold of too.
struct Held(Arc<Mutex<Reading>>);

impl http_body::Body for Held {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).poll(cx)
    }

    fn is_end_stream(&self) -> bool {
        let reading = self.0.lock().unwrap_or_else(|e| e.into_inner());
        reading.over || reading.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let reading = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if reading.over {
            SizeHint::with_exact(0)
        } else {
            reading.body.size_hint()
        }
    }
}

/// Lets a client that is still sending hear a "no".
///
/// A request refused before its body was read (too large, not signed in, no such route) is
/// answered while its sender may still be writing. Closing the connection on unread bytes resets
/// it, and the sender then reports a broken pipe in place of the answer: always on some systems,
/// now and then on others. So what is left of the body is read and thrown away first, up to a
/// bound of size and of time; past either the connection closes as it would have.
pub async fn hear_the_body_out(req: Request, next: Next) -> Response {
    // A client that asked first (Expect: 100-continue) is waiting for the answer, not sending,
    // and reading its body would tell it to go ahead.
    let asked_first = req.headers().contains_key(header::EXPECT);
    let (parts, body) = req.into_parts();
    let reading = Arc::new(Mutex::new(Reading { body, over: false }));
    let req = Request::from_parts(parts, Body::new(Held(reading.clone())));
    let resp = next.run(req).await;
    if !asked_first && (resp.status().is_client_error() || resp.status().is_server_error()) {
        let rest = async {
            let mut spare = SPARE_BYTES;
            while spare > 0 {
                let frame = std::future::poll_fn(|cx| {
                    reading.lock().unwrap_or_else(|e| e.into_inner()).poll(cx)
                })
                .await;
                match frame {
                    Some(Ok(frame)) => {
                        spare = spare.saturating_sub(frame.data_ref().map_or(0, Bytes::len))
                    }
                    // The end of the body, or a sender that went away.
                    _ => break,
                }
            }
        };
        let _ = tokio::time::timeout(SPARE_TIME, rest).await;
    }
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
