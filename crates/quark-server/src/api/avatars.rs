//! Profile pictures: `PUT`, `DELETE` and `GET /users/{username}/avatar`.
//!
//! A picture is sent as the raw bytes of a PNG, JPEG or WebP file of at most
//! [`AVATAR_MAX_BYTES`]. Its kind is read from its first bytes; the `Content-Type` a client
//! sends is never trusted. The server does not decode or resize it: the dashboard crops and
//! encodes pictures in the browser, and anything that passes these checks is served back only as
//! the image type its bytes declare, with `nosniff` and a policy that lets it run nothing.
//!
//! Each picture has a version, a digest of its bytes, and is served at a URL that carries it
//! ([`quark_model::avatar_url`]). Under that URL the bytes never change, so browsers keep them for
//! good; a URL whose version is not the current one is answered with the current picture, but
//! never cached.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::body::Body as RawBody;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use quark_model::{AVATAR_MAX_BYTES, ApiError, AuditOutcome, AvatarKind, User};
use quark_store::UserRow;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::auth::{Auth, Reader, Writer, refuse};
use crate::error::{ApiResult, AppError, Path, Query};
use crate::state::AppState;

/// How long a browser keeps a picture under its versioned URL: a year, the usual "for good".
const IMMUTABLE: &str = "private, max-age=31536000, immutable";
/// For a URL without the current version: the browser asks again each time.
const REVALIDATE: &str = "private, no-cache";

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/users/{username}/avatar",
        get(read).put(set).delete(remove),
    )
}

/// Username to picture URL, for everyone who has a picture. For lists that name people by
/// username alone (repositories): one small query, never the bytes.
pub type Pictures = HashMap<String, String>;

pub async fn pictures(state: &AppState) -> ApiResult<Pictures> {
    Ok(state
        .store
        .avatar_versions()
        .await?
        .into_iter()
        .map(|(username, version)| {
            let url = quark_model::avatar_url(&username, &version);
            (username, url)
        })
        .collect())
}

/// The version of a picture: the start of the SHA-256 of its bytes. 64 bits tell one person's
/// pictures apart for good.
pub fn version_of(bytes: &[u8]) -> String {
    hex::encode(&Sha256::digest(bytes)[..8])
}

fn no_user(username: &str) -> AppError {
    ApiError::not_found(format!("user {username}")).into()
}

fn too_large() -> AppError {
    AppError::from(
        ApiError::invalid(format!(
            "The picture is larger than {} KiB.",
            AVATAR_MAX_BYTES / 1024
        ))
        .hint("Crop or compress it first. The dashboard crops a picture to 512 by 512 pixels."),
    )
    .with_status(StatusCode::PAYLOAD_TOO_LARGE)
}

/// The user whose picture `auth` wants to change: their own, or anyone's for an admin. Checked
/// before the body is read, so a refused upload is never buffered.
async fn changeable(
    state: &AppState,
    auth: &Auth,
    username: &str,
    route: &str,
) -> ApiResult<UserRow> {
    if username != auth.username() && !auth.is_admin() {
        return Err(refuse(
            state,
            auth,
            route,
            "Only admins can change other people's pictures.",
            "You can change your own picture.",
        )
        .await);
    }
    if username == auth.username() {
        return Ok(auth.user.clone());
    }
    state
        .store
        .user_by_username(username)
        .await?
        .ok_or_else(|| no_user(username))
}

/// `PUT /users/{username}/avatar`: the body is the picture's bytes. Answers with the user.
async fn set(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(username): Path<String>,
    headers: HeaderMap,
    body: RawBody,
) -> ApiResult<Json<User>> {
    let target = changeable(
        &state,
        &auth,
        &username,
        "PUT /api/v1/users/{username}/avatar",
    )
    .await?;
    // A declared length over the limit is refused before a byte is read; an undeclared one (a
    // chunked upload) is cut off as soon as it passes the limit.
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > AVATAR_MAX_BYTES as u64) {
        return Err(too_large());
    }
    let bytes = axum::body::to_bytes(body, AVATAR_MAX_BYTES)
        .await
        .map_err(|_| too_large())?;
    if bytes.is_empty() {
        return Err(ApiError::invalid("The request has no picture.")
            .hint("Send the bytes of a PNG, JPEG or WebP file as the body.")
            .into());
    }
    let Some(kind) = AvatarKind::sniff(&bytes) else {
        return Err(AppError::from(
            ApiError::invalid("The picture must be a PNG, JPEG or WebP file.")
                .hint("Its type is read from the file itself, whatever Content-Type says."),
        )
        .with_status(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    };
    let version = version_of(&bytes);
    let now = state.now();
    state
        .store
        .set_avatar(&target.id, &version, kind.content_type(), &bytes, now)
        .await?;
    let updated = state
        .store
        .user_by_id(&target.id)
        .await?
        .ok_or_else(|| no_user(&username))?;
    state
        .audit(
            &auth.actor(),
            "user.avatar_set",
            Some(&target.username),
            AuditOutcome::Ok,
            if target.id == auth.user.id {
                format!("{} changed their picture.", auth.username())
            } else {
                format!("{} changed {}'s picture.", auth.username(), target.username)
            },
        )
        .await;
    state
        .hub
        .changed("users", Some(&target.id), Some(&target.username));
    Ok(Json(state.user_view(&updated)))
}

/// `DELETE /users/{username}/avatar`. Removing a picture that is not there is not an error.
async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(username): Path<String>,
) -> ApiResult<StatusCode> {
    let target = changeable(
        &state,
        &auth,
        &username,
        "DELETE /api/v1/users/{username}/avatar",
    )
    .await?;
    if state.store.delete_avatar(&target.id).await? {
        state
            .audit(
                &auth.actor(),
                "user.avatar_delete",
                Some(&target.username),
                AuditOutcome::Ok,
                if target.id == auth.user.id {
                    format!("{} removed their picture.", auth.username())
                } else {
                    format!("{} removed {}'s picture.", auth.username(), target.username)
                },
            )
            .await;
        state
            .hub
            .changed("users", Some(&target.id), Some(&target.username));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadQuery {
    v: Option<String>,
}

/// `GET /users/{username}/avatar`: the picture's bytes. Anyone signed in may read anyone's, as
/// they may read the directory.
async fn read(
    State(state): State<AppState>,
    Reader(_): Reader,
    Path(username): Path<String>,
    Query(q): Query<ReadQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let none = || AppError::from(ApiError::not_found(format!("picture of {username}")));
    let user = state
        .store
        .user_by_username(&username)
        .await?
        .ok_or_else(|| no_user(&username))?;
    let pic = state.store.avatar_of(&user.id).await?.ok_or_else(none)?;
    // What is served is decided by the bytes again, not by the stored type, so no row could ever
    // make this answer anything but one of the three kinds.
    let Some(kind) = AvatarKind::sniff(&pic.bytes) else {
        return Err(AppError::internal(anyhow::anyhow!(
            "the picture of {username} is not a picture"
        )));
    };
    let etag = format!("\"{}\"", pic.version);
    let current = q.v.as_deref() == Some(pic.version.as_str());
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"));
    let mut resp = if unchanged {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        pic.bytes.into_response()
    };
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(kind.content_type()),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if current { IMMUTABLE } else { REVALIDATE }),
    );
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    h.insert(
        header::HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline"),
    );
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_follow_the_bytes() {
        assert_eq!(version_of(b"one"), version_of(b"one"));
        assert_ne!(version_of(b"one"), version_of(b"two"));
        assert_eq!(version_of(b"one").len(), 16);
    }
}
