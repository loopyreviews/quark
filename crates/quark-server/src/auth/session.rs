//! Browser sessions: the cookies, and starting and ending a session.
//!
//! The session cookie is an opaque random value, stored only as its SHA-256, HttpOnly and
//! SameSite=Lax, and `Secure` when the dashboard is served over HTTPS. Its companion `quark_csrf`
//! is readable by the dashboard's script, which echoes it in `X-Quark-CSRF` on every unsafe
//! request; the server compares the header with the value stored with the session, so another
//! site can neither read nor forge it.
//!
//! Sessions slide: each use more than [`REFRESH_EVERY`] after the last pushes the expiry out to
//! [`IDLE`] from now (so a busy dashboard costs one write per few minutes, not one per request),
//! but never past [`ABSOLUTE`] after sign-in.

use axum::http::{HeaderMap, HeaderValue, header};
use chrono::{DateTime, Duration, Utc};
use quark_store::{NewSession, UserRow};

use crate::audit::Caller;
use crate::auth::secrets;
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "quark_session";
pub const CSRF_COOKIE: &str = "quark_csrf";
pub const CSRF_HEADER: &str = "x-quark-csrf";

/// A session ends after this long without use.
pub const IDLE: Duration = Duration::days(14);
/// A session ends this long after sign-in, used or not.
pub const ABSOLUTE: Duration = Duration::days(30);
/// Uses closer together than this do not move the expiry.
pub const REFRESH_EVERY: Duration = Duration::minutes(5);

/// The expiry of a session used at `now` that started at `created`.
pub fn expiry(created: DateTime<Utc>, now: DateTime<Utc>) -> DateTime<Utc> {
    (now + IDLE).min(created + ABSOLUTE)
}

/// The value of cookie `name`, if the request has it.
pub fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

fn cookie(name: &str, value: &str, max_age: i64, http_only: bool, secure: bool) -> HeaderValue {
    let mut c = format!("{name}={value}; Path=/; Max-Age={max_age}; SameSite=Lax");
    if http_only {
        c.push_str("; HttpOnly");
    }
    if secure {
        c.push_str("; Secure");
    }
    // Both values are base64url, so the header is always valid.
    HeaderValue::from_str(&c).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// The two cookies of a session that lasts until `expires_at`.
pub fn session_cookies(
    state: &AppState,
    value: &str,
    csrf: &str,
    expires_at: DateTime<Utc>,
) -> [HeaderValue; 2] {
    let secure = state.config.secure_cookies();
    let max_age = (expires_at - state.now()).num_seconds().max(0);
    [
        cookie(SESSION_COOKIE, value, max_age, true, secure),
        cookie(CSRF_COOKIE, csrf, max_age, false, secure),
    ]
}

/// Cookies that remove both.
pub fn clear_cookies(state: &AppState) -> [HeaderValue; 2] {
    let secure = state.config.secure_cookies();
    [
        cookie(SESSION_COOKIE, "", 0, true, secure),
        cookie(CSRF_COOKIE, "", 0, false, secure),
    ]
}

/// Starts a session for `user` and returns the cookies that carry it.
pub async fn start(
    state: &AppState,
    user: &UserRow,
    caller: &Caller,
) -> Result<[HeaderValue; 2], quark_store::StoreError> {
    let now = state.now();
    let value = secrets::opaque();
    let csrf = secrets::opaque();
    let expires_at = expiry(now, now);
    state
        .store
        .insert_session(&NewSession {
            hash: secrets::hash(&value),
            user_id: user.id.clone(),
            csrf: csrf.clone(),
            created_at: now,
            expires_at,
            ip: caller.ip.clone(),
            user_agent: caller.user_agent.clone(),
        })
        .await?;
    state.store.touch_user_seen(&user.id, now).await?;
    Ok(session_cookies(state, &value, &csrf, expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_are_read_from_any_header() {
        let mut h = HeaderMap::new();
        h.append(
            header::COOKIE,
            HeaderValue::from_static("a=1; quark_session=abc"),
        );
        h.append(
            header::COOKIE,
            HeaderValue::from_static("quark_csrf=\"def\""),
        );
        assert_eq!(read_cookie(&h, SESSION_COOKIE).as_deref(), Some("abc"));
        assert_eq!(read_cookie(&h, CSRF_COOKIE).as_deref(), Some("def"));
        assert_eq!(read_cookie(&h, "missing"), None);
        h.append(header::COOKIE, HeaderValue::from_static("empty="));
        assert_eq!(read_cookie(&h, "empty"), None);
    }

    #[test]
    fn cookie_attributes() {
        let c = cookie(SESSION_COOKIE, "v", 60, true, true);
        assert_eq!(
            c.to_str().unwrap(),
            "quark_session=v; Path=/; Max-Age=60; SameSite=Lax; HttpOnly; Secure"
        );
        let c = cookie(CSRF_COOKIE, "v", 60, false, false);
        assert_eq!(
            c.to_str().unwrap(),
            "quark_csrf=v; Path=/; Max-Age=60; SameSite=Lax"
        );
    }

    #[test]
    fn expiry_slides_up_to_the_absolute_limit() {
        let t0 = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        assert_eq!(expiry(t0, t0), t0 + IDLE);
        assert_eq!(expiry(t0, t0 + Duration::days(10)), t0 + Duration::days(24));
        assert_eq!(expiry(t0, t0 + Duration::days(20)), t0 + ABSOLUTE);
    }
}
