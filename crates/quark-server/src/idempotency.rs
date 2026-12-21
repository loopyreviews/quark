//! Safe retries for routes that create things: the `Idempotency-Key` header.
//!
//! Put [`idempotent`] on a create route:
//! `post(handler).route_layer(from_fn_with_state(state, idempotency::idempotent))`. A request
//! with the header claims the key for its user before the handler runs:
//!
//! - a new key runs the handler; a successful (2xx) response is kept for 24 hours, sealed with a
//!   subkey of the master key because it can hold a secret shown once (a new token, an invite
//!   link); any other response gives the key back, so a corrected retry can use it;
//! - the same key with the same method, path, query and body answers with the kept response and
//!   `Idempotent-Replayed: true`;
//! - the same key with a different request is a `conflict`;
//! - while the first request with a key is still running, a second waits for it and then replays
//!   its response, so two concurrent requests create one thing.
//!
//! Requests without the header, or that are not signed in, pass straight through (the handler
//! refuses the latter).

use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use quark_model::ApiError;
use quark_store::Claim;
use sha2::{Digest, Sha256};

use crate::error::AppError;
use crate::middleware::BODY_LIMIT;
use crate::state::AppState;

pub const HEADER: &str = "idempotency-key";
pub const REPLAYED_HEADER: &str = "idempotent-replayed";
/// How long a key is kept.
pub const KEEP_FOR: Duration = Duration::from_secs(24 * 3600);
/// A claim with no response after this long belongs to a request that died with its server.
const ABANDON_AFTER: Duration = Duration::from_secs(120);
/// How long a second request waits for the first before giving up.
const WAIT_FOR: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(25);
const SEAL_PURPOSE: &str = "idempotency-response";

/// Gives the key back if the request is dropped before it finishes (the client went away), so a
/// retry does not wait for a response that will never come.
struct ClaimGuard {
    state: AppState,
    user_id: String,
    key: String,
    armed: bool,
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        if self.armed {
            let state = self.state.clone();
            let user_id = std::mem::take(&mut self.user_id);
            let key = std::mem::take(&mut self.key);
            tokio::spawn(async move {
                let _ = state.store.release_idempotency_key(&user_id, &key).await;
            });
        }
    }
}

/// The middleware. See the module documentation.
pub async fn idempotent(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(key) = req.headers().get(HEADER) else {
        return next.run(req).await;
    };
    let key = match key.to_str().ok().map(str::trim) {
        Some(k) if !k.is_empty() && k.len() <= 128 && k.bytes().all(|b| b.is_ascii_graphic()) => {
            k.to_string()
        }
        _ => {
            return AppError::from(ApiError::invalid(
                "The Idempotency-Key header must be 1 to 128 visible characters.",
            ))
            .into_response();
        }
    };

    let (mut parts, body) = req.into_parts();
    let Ok(auth) = crate::auth::authenticate(&mut parts, &state).await else {
        // Not signed in: the handler gives the proper refusal.
        return next.run(Request::from_parts(parts, body)).await;
    };
    let bytes = match axum::body::to_bytes(body, BODY_LIMIT).await {
        Ok(b) => b,
        Err(_) => return AppError::too_large(BODY_LIMIT).into_response(),
    };

    let mut digest = Sha256::new();
    digest.update(parts.method.as_str());
    digest.update([0]);
    digest.update(parts.uri.path());
    digest.update([0]);
    digest.update(parts.uri.query().unwrap_or(""));
    digest.update([0]);
    digest.update(&bytes);
    let request_hash = hex::encode(digest.finalize());

    let user_id = auth.user.id.clone();
    let deadline = tokio::time::Instant::now() + WAIT_FOR;
    loop {
        let claim = state
            .store
            .claim_idempotency_key(
                &user_id,
                &key,
                &request_hash,
                state.now(),
                KEEP_FOR,
                ABANDON_AFTER,
            )
            .await;
        match claim {
            Ok(Claim::Fresh) => break,
            Ok(Claim::Replay { response, .. }) => return replay(&state, &response),
            Ok(Claim::Mismatch) => {
                return AppError::from(
                    ApiError::conflict(
                        "This Idempotency-Key was already used with a different request.",
                    )
                    .hint("Use a new key for a new request."),
                )
                .into_response();
            }
            Ok(Claim::InFlight) => {
                if tokio::time::Instant::now() >= deadline {
                    return AppError::from(
                        ApiError::conflict(
                            "A request with this Idempotency-Key is still being handled.",
                        )
                        .hint("Send it again in a moment to get its response."),
                    )
                    .retry_after(1)
                    .into_response();
                }
                tokio::time::sleep(POLL).await;
            }
            Err(e) => return AppError::from(e).into_response(),
        }
    }

    let mut guard = ClaimGuard {
        state: state.clone(),
        user_id: user_id.clone(),
        key: key.clone(),
        armed: true,
    };
    let resp = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;

    if !resp.status().is_success() {
        guard.armed = false;
        if let Err(e) = state.store.release_idempotency_key(&user_id, &key).await {
            tracing::error!(error = %e, "cannot release an idempotency key");
        }
        return resp;
    }

    let (resp_parts, resp_body) = resp.into_parts();
    let body = match axum::body::to_bytes(resp_body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => {
            return AppError::internal(anyhow::anyhow!("cannot read a response: {e}"))
                .into_response();
        }
    };
    let content_type = resp_parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let stored = encode(resp_parts.status.as_u16(), &content_type, &body);
    let sealed = state.keys.seal(SEAL_PURPOSE, &stored);
    guard.armed = false;
    if let Err(e) = state
        .store
        .complete_idempotency_key(&user_id, &key, resp_parts.status.as_u16(), &sealed)
        .await
    {
        tracing::error!(error = %e, "cannot keep an idempotent response");
    }
    Response::from_parts(resp_parts, Body::from(body))
}

/// `status (2 bytes) || content-type length (2 bytes) || content type || body`.
fn encode(status: u16, content_type: &str, body: &[u8]) -> Vec<u8> {
    let ct = content_type.as_bytes();
    let ct_len = u16::try_from(ct.len()).unwrap_or(0);
    let mut out = Vec::with_capacity(4 + ct.len() + body.len());
    out.extend_from_slice(&status.to_be_bytes());
    out.extend_from_slice(&ct_len.to_be_bytes());
    out.extend_from_slice(&ct[..usize::from(ct_len)]);
    out.extend_from_slice(body);
    out
}

fn decode(b: &[u8]) -> Option<(u16, String, Vec<u8>)> {
    let status = u16::from_be_bytes([*b.first()?, *b.get(1)?]);
    let ct_len = usize::from(u16::from_be_bytes([*b.get(2)?, *b.get(3)?]));
    let ct = std::str::from_utf8(b.get(4..4 + ct_len)?).ok()?.to_string();
    Some((status, ct, b.get(4 + ct_len..)?.to_vec()))
}

fn replay(state: &AppState, sealed: &[u8]) -> Response {
    let decoded = state
        .keys
        .open(SEAL_PURPOSE, sealed)
        .ok()
        .and_then(|b| decode(&b));
    let Some((status, content_type, body)) = decoded else {
        return AppError::internal(anyhow::anyhow!(
            "a kept idempotent response cannot be opened"
        ))
        .into_response();
    };
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    if let Ok(v) = HeaderValue::from_str(&content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    resp.headers_mut()
        .insert(REPLAYED_HEADER, HeaderValue::from_static("true"));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_round_trip() {
        let e = encode(201, "application/json", b"{\"a\":1}");
        assert_eq!(
            decode(&e),
            Some((201, "application/json".into(), b"{\"a\":1}".to_vec()))
        );
        assert_eq!(decode(&[0, 1]), None);
        assert_eq!(decode(&[0, 200, 0, 9, b'x']), None);
    }
}
