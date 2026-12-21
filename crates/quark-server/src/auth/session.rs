//! Browser sessions: the cookies, and starting and ending a session.
//!
//! The session cookie is an opaque random value, stored only as its SHA-256, HttpOnly and
//! SameSite=Lax. Its companion `quark_csrf` is readable by the dashboard's script, which echoes
//! it in `X-Quark-CSRF` on every unsafe request; the server compares the header with the value
//! stored with the session, so another site can neither read nor forge it.
//!
//! Over HTTPS both cookies are `Secure` and carry the `__Host-` prefix
//! (`__Host-quark_session`, `__Host-quark_csrf`), and only those names are read. Services run
//! on hostnames beside the dashboard's, and a page on a sibling hostname can plant a cookie for
//! the domain they share; a browser refuses to let anything but the dashboard's own host set a
//! `__Host-` cookie, so a planted session is never the one that is read. Over plain HTTP (a
//! node port, a port forward) the plain names are used, since a browser would not keep the
//! others. Which of the two a request is, is its [`Door`].
//!
//! Sessions slide: each use more than [`REFRESH_EVERY`] after the last pushes the expiry out to
//! [`IDLE`] from now (so a busy dashboard costs one write per few minutes, not one per request),
//! but never past [`ABSOLUTE`] after sign-in.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, header};
use chrono::{DateTime, Duration, Utc};
use quark_store::{NewSession, UserRow};

use crate::audit::Caller;
use crate::auth::secrets;
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "quark_session";
pub const CSRF_COOKIE: &str = "quark_csrf";
/// The names over HTTPS.
pub const HOST_SESSION_COOKIE: &str = "__Host-quark_session";
pub const HOST_CSRF_COOKIE: &str = "__Host-quark_csrf";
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

/// How a request reached the dashboard: over HTTPS at its own address, or over plain HTTP
/// through some side door. It decides the names and flags of the cookies set and read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Door {
    pub https: bool,
}

impl Door {
    /// The door of a request. The public gateway marks a request it knows came over HTTPS
    /// when it hands it over. Any other request is taken to be at the address `QUARK_BASE_URL`
    /// names, with its scheme, when it asks for that host and port; anything else (a node
    /// port, a port forward, an address inside the cluster) is plain HTTP.
    pub fn of(parts: &Parts, state: &AppState) -> Door {
        if let Some(d) = parts.extensions.get::<Door>() {
            return *d;
        }
        let base = &state.config.base_url;
        let asked = parts
            .headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .or_else(|| parts.uri.authority().map(|a| a.as_str()))
            .unwrap_or("");
        Door {
            https: base.scheme() == "https" && same_address(asked, base),
        }
    }

    pub fn session_cookie(self) -> &'static str {
        if self.https {
            HOST_SESSION_COOKIE
        } else {
            SESSION_COOKIE
        }
    }

    pub fn csrf_cookie(self) -> &'static str {
        if self.https {
            HOST_CSRF_COOKIE
        } else {
            CSRF_COOKIE
        }
    }

    /// `https` or `http`.
    pub fn scheme(self) -> &'static str {
        if self.https { "https" } else { "http" }
    }
}

impl FromRequestParts<AppState> for Door {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(Door::of(parts, state))
    }
}

/// Whether the `Host` a request asked for is the host and port of `base`. A host without a port
/// is on its scheme's own port, like the base address when that names none.
fn same_address(asked: &str, base: &url::Url) -> bool {
    let asked = asked.trim();
    // An IPv6 literal keeps its brackets; the port, if any, follows the last colon after them.
    let (host, port) = match asked.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => match p.parse::<u16>() {
            Ok(p) => (h, Some(p)),
            Err(_) => return false,
        },
        _ => (asked, None),
    };
    let Some(base_host) = base.host_str() else {
        return false;
    };
    host.trim_end_matches('.').eq_ignore_ascii_case(base_host)
        && match port {
            Some(p) => Some(p) == base.port_or_known_default(),
            None => base.port().is_none(),
        }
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

/// The two cookies of a session that lasts until `expires_at`, for a request through `door`.
pub fn session_cookies(
    state: &AppState,
    door: Door,
    value: &str,
    csrf: &str,
    expires_at: DateTime<Utc>,
) -> [HeaderValue; 2] {
    let max_age = (expires_at - state.now()).num_seconds().max(0);
    [
        cookie(door.session_cookie(), value, max_age, true, door.https),
        cookie(door.csrf_cookie(), csrf, max_age, false, door.https),
    ]
}

/// Cookies that remove both.
pub fn clear_cookies(door: Door) -> [HeaderValue; 2] {
    [
        cookie(door.session_cookie(), "", 0, true, door.https),
        cookie(door.csrf_cookie(), "", 0, false, door.https),
    ]
}

/// Starts a session for `user` and returns the cookies that carry it.
pub async fn start(
    state: &AppState,
    user: &UserRow,
    caller: &Caller,
    door: Door,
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
    Ok(session_cookies(state, door, &value, &csrf, expires_at))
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
    fn over_https_the_cookies_are_bound_to_the_host() {
        let door = Door { https: true };
        let [session, csrf] = clear_cookies(door);
        assert_eq!(
            session.to_str().unwrap(),
            "__Host-quark_session=; Path=/; Max-Age=0; SameSite=Lax; HttpOnly; Secure"
        );
        assert_eq!(
            csrf.to_str().unwrap(),
            "__Host-quark_csrf=; Path=/; Max-Age=0; SameSite=Lax; Secure"
        );
        let door = Door { https: false };
        let [session, csrf] = clear_cookies(door);
        assert!(session.to_str().unwrap().starts_with("quark_session=;"));
        assert!(!session.to_str().unwrap().contains("Secure"));
        assert!(csrf.to_str().unwrap().starts_with("quark_csrf=;"));
    }

    #[test]
    fn the_base_address_is_told_from_a_side_door() {
        let base = url::Url::parse("https://quark.example.com").unwrap();
        for asked in [
            "quark.example.com",
            "QUARK.example.com",
            "quark.example.com.",
            "quark.example.com:443",
        ] {
            assert!(same_address(asked, &base), "{asked}");
        }
        for asked in [
            "",
            "quark.example.com:8080",
            "quark.example.com:x",
            "node-1.example.net:30080",
            "evil-quark.example.com",
            "192.0.2.10:30080",
            "[2001:db8::1]:30080",
            "[2001:db8::1]",
        ] {
            assert!(!same_address(asked, &base), "{asked}");
        }
        let base = url::Url::parse("http://[2001:db8::1]:8080").unwrap();
        assert!(same_address("[2001:db8::1]:8080", &base));
        assert!(!same_address("[2001:db8::1]", &base));
    }

    #[test]
    fn expiry_slides_up_to_the_absolute_limit() {
        let t0 = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        assert_eq!(expiry(t0, t0), t0 + IDLE);
        assert_eq!(expiry(t0, t0 + Duration::days(10)), t0 + Duration::days(24));
        assert_eq!(expiry(t0, t0 + Duration::days(20)), t0 + ABSOLUTE);
    }
}
