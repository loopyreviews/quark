//! Who is calling, and what they may do.
//!
//! A request is signed in by an API token (`Authorization: Bearer qk_...`) or by the session
//! cookie. Handlers say what they need by the extractor they take:
//!
//! | Extractor | Needs |
//! |---|---|
//! | [`Reader`] | any signed-in user; a token needs `read` |
//! | [`Writer`] | a token needs `write` |
//! | [`Admin`] | the admin role, and for a token the `admin` scope |
//! | [`SessionOnly`] | a browser session, not a token (changing the password, approving a device) |
//! | [`TokenCreator`] | a session, or an admin's token with the `admin` scope |
//!
//! A token never grants more than its user's role allows: `admin` only counts for admins, and the
//! `registry` scope alone grants nothing in the API. A disabled user's sessions and tokens stop
//! working at once, because every request reads the user afresh. Refusals of writes are audited.

pub mod limiter;
pub mod password;
pub mod secrets;
pub mod session;
pub mod setup;

use std::sync::Arc;

use axum::extract::{FromRequestParts, MatchedPath};
use axum::http::request::Parts;
use axum::http::{Method, header};
use chrono::{DateTime, Utc};
use quark_model::user::TOKEN_PREFIX;
use quark_model::{ApiError, AuditOutcome, ErrorCode, Scope};
use quark_store::UserRow;

use crate::audit::{Actor, Caller};
use crate::error::AppError;
use crate::middleware::RequestCtx;
use crate::state::AppState;

/// How the request was signed in.
#[derive(Clone, Debug)]
pub enum Credential {
    Session {
        /// SHA-256 of the cookie.
        hash: String,
        created_at: DateTime<Utc>,
    },
    Token {
        id: String,
        name: String,
        scopes: Vec<Scope>,
        /// SHA-256 of the secret, to check later that the token still works.
        hash: String,
    },
}

/// A signed-in caller.
#[derive(Clone, Debug)]
pub struct Auth {
    pub user: UserRow,
    pub credential: Credential,
    pub caller: Caller,
}

impl Auth {
    pub fn username(&self) -> &str {
        &self.user.username
    }

    pub fn is_session(&self) -> bool {
        matches!(self.credential, Credential::Session { .. })
    }

    pub fn token_id(&self) -> Option<&str> {
        match &self.credential {
            Credential::Token { id, .. } => Some(id),
            Credential::Session { .. } => None,
        }
    }

    pub fn token_name(&self) -> Option<&str> {
        match &self.credential {
            Credential::Token { name, .. } => Some(name),
            Credential::Session { .. } => None,
        }
    }

    /// Whether this request may act with `scope`: the credential carries it and the role allows it.
    pub fn allows(&self, scope: Scope) -> bool {
        if scope == Scope::Admin && !self.user.is_admin() {
            return false;
        }
        match &self.credential {
            Credential::Session { .. } => true,
            Credential::Token { scopes, .. } => scopes.contains(&scope),
        }
    }

    /// Whether this request may use admin routes.
    pub fn is_admin(&self) -> bool {
        self.allows(Scope::Admin)
    }

    /// The caller, for the audit log.
    pub fn actor(&self) -> Actor {
        Actor {
            name: self.user.username.clone(),
            token: self.token_name().map(Into::into),
            agent: self.caller.agent.clone(),
            ip: self.caller.ip.clone(),
        }
    }
}

fn unauthenticated(message: &str, hint: &str) -> AppError {
    ApiError::new(ErrorCode::Unauthenticated, message)
        .hint(hint)
        .into()
}

fn is_unsafe(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn ctx(parts: &Parts) -> Option<Arc<RequestCtx>> {
    parts.extensions.get::<Arc<RequestCtx>>().cloned()
}

/// Works out who is calling. The result is kept in the request, so several extractors (and the
/// idempotency layer) authenticate once.
pub async fn authenticate(parts: &mut Parts, state: &AppState) -> Result<Auth, AppError> {
    if let Some(auth) = parts.extensions.get::<Auth>() {
        return Ok(auth.clone());
    }
    let auth = resolve(parts, state).await?;
    if let Some(c) = ctx(parts) {
        c.set_actor(auth.username());
    }
    parts.extensions.insert(auth.clone());
    Ok(auth)
}

async fn resolve(parts: &Parts, state: &AppState) -> Result<Auth, AppError> {
    let caller = Caller::from_parts(parts);
    if let Some(value) = parts.headers.get(header::AUTHORIZATION) {
        let value = value.to_str().unwrap_or("");
        let token = value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
            .map(str::trim);
        return match token {
            Some(t) => by_token(state, t, caller).await,
            None => Err(unauthenticated(
                "The Authorization header must carry an API token as Bearer qk_....",
                "Create a token with quark auth login, or in the dashboard under Tokens.",
            )),
        };
    }
    // Only the cookie this door's sign-in sets is a session. Over HTTPS that is the one bound
    // to the dashboard's host, which no page on a neighbouring hostname can plant.
    let door = session::Door::of(parts, state);
    match session::read_cookie(&parts.headers, door.session_cookie()) {
        Some(cookie) => by_session(parts, state, door, &cookie, caller).await,
        None => Err(ApiError::unauthenticated().into()),
    }
}

async fn by_token(state: &AppState, secret: &str, caller: Caller) -> Result<Auth, AppError> {
    let now = state.now();
    if !secret.starts_with(TOKEN_PREFIX) {
        return Err(unauthenticated(
            "That is not a Quark API token: they start with qk_.",
            "Create a token with quark auth login, or in the dashboard under Tokens.",
        ));
    }
    let hash = secrets::hash(secret);
    let Some((token, user)) = state.store.token_with_user(&hash).await? else {
        return Err(unauthenticated(
            "This API token is not valid. It may have been deleted.",
            "Sign in again with quark auth login, or create a new token.",
        ));
    };
    if token.is_expired(now) {
        return Err(unauthenticated(
            "This API token has expired.",
            "Sign in again with quark auth login, or create a new token.",
        ));
    }
    if !user.is_active() {
        return Err(unauthenticated(
            "This account is disabled, so its tokens do not work.",
            "Ask an admin to enable the account.",
        ));
    }
    state.token_use.record(&token.id, now);
    Ok(Auth {
        user,
        credential: Credential::Token {
            id: token.id,
            name: token.name,
            scopes: token.scopes,
            hash,
        },
        caller,
    })
}

async fn by_session(
    parts: &Parts,
    state: &AppState,
    door: session::Door,
    cookie: &str,
    caller: Caller,
) -> Result<Auth, AppError> {
    let now = state.now();
    let hash = secrets::hash(cookie);
    let ended = |message: &str| {
        // Tell the browser to drop cookies that no longer work.
        if let Some(c) = ctx(parts) {
            for v in session::clear_cookies(door) {
                c.add_cookie(v);
            }
        }
        unauthenticated(message, "Sign in again.")
    };
    let Some((sess, user)) = state.store.session_with_user(&hash, now).await? else {
        return Err(ended("Your session has ended."));
    };
    if !user.is_active() {
        state.store.delete_session(&hash).await?;
        return Err(ended("This account is disabled."));
    }
    if now >= sess.created_at + session::ABSOLUTE {
        state.store.delete_session(&hash).await?;
        return Err(ended("Your session has ended."));
    }

    let auth = Auth {
        user,
        credential: Credential::Session {
            hash: hash.clone(),
            created_at: sess.created_at,
        },
        caller,
    };

    if is_unsafe(&parts.method) {
        let header = parts
            .headers
            .get(session::CSRF_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if header.is_empty() || !secrets::same(header, &sess.csrf) {
            let message = if header.is_empty() {
                format!(
                    "This request needs the X-Quark-CSRF header, set to the value of the {} cookie.",
                    door.csrf_cookie()
                )
            } else {
                "The X-Quark-CSRF header does not match this session.".to_string()
            };
            return Err(deny(
                state,
                parts,
                &auth,
                &message,
                "Reload the page and try again.",
            )
            .await);
        }
    }

    if now - sess.last_seen_at >= session::REFRESH_EVERY {
        let expires_at = session::expiry(sess.created_at, now);
        if state.store.refresh_session(&hash, now, expires_at).await? {
            state.store.touch_user_seen(&auth.user.id, now).await?;
            // The cookie carries the same value; only its lifetime is renewed.
            if let Some(c) = ctx(parts) {
                for v in session::session_cookies(state, door, cookie, &sess.csrf, expires_at) {
                    c.add_cookie(v);
                }
            }
        }
    }
    Ok(auth)
}

/// Refuses a signed-in caller with `forbidden`, auditing the refusal when it was a write.
pub async fn deny(
    state: &AppState,
    parts: &Parts,
    auth: &Auth,
    message: &str,
    hint: &str,
) -> AppError {
    if is_unsafe(&parts.method) {
        let route = parts
            .extensions
            .get::<MatchedPath>()
            .map(|p| p.as_str().to_string())
            .unwrap_or_else(|| parts.uri.path().to_string());
        return refuse(
            state,
            auth,
            &format!("{} {route}", parts.method),
            message,
            hint,
        )
        .await;
    }
    ApiError::forbidden(message).hint(hint).into()
}

/// Refuses a write with `forbidden` and records the refusal; `target` names the route, like
/// `PATCH /api/v1/users/{username}`.
pub async fn refuse(
    state: &AppState,
    auth: &Auth,
    target: &str,
    message: &str,
    hint: &str,
) -> AppError {
    state
        .audit(
            &auth.actor(),
            "access.denied",
            Some(target),
            AuditOutcome::Denied,
            message,
        )
        .await;
    ApiError::forbidden(message).hint(hint).into()
}

/// Whether the credential behind `auth` still works now: for event streams, which outlive the
/// request that opened them.
pub async fn still_valid(state: &AppState, auth: &Auth) -> bool {
    let now = state.now();
    let found = match &auth.credential {
        Credential::Session { hash, .. } => state
            .store
            .session_with_user(hash, now)
            .await
            .ok()
            .flatten()
            .map(|(_, u)| u),
        Credential::Token { hash, .. } => match state.store.token_with_user(hash).await {
            Ok(Some((t, u))) if !t.is_expired(now) => Some(u),
            _ => None,
        },
    };
    found.is_some_and(|u| u.is_active())
}

/// Any signed-in user; a token needs the `read` scope.
#[derive(Clone, Debug)]
pub struct Reader(pub Auth);
/// A token needs the `write` scope.
#[derive(Clone, Debug)]
pub struct Writer(pub Auth);
/// The admin role and, for a token, the `admin` scope.
#[derive(Clone, Debug)]
pub struct Admin(pub Auth);
/// A browser session.
#[derive(Clone, Debug)]
pub struct SessionOnly(pub Auth);
/// A session, or a token with the `admin` scope held by an admin.
#[derive(Clone, Debug)]
pub struct TokenCreator(pub Auth);

#[derive(Clone, Copy)]
enum Need {
    Read,
    Write,
    Admin,
    Session,
    TokenCreator,
}

async fn require(parts: &mut Parts, state: &AppState, need: Need) -> Result<Auth, AppError> {
    let auth = authenticate(parts, state).await?;
    let refusal: Option<(&str, &str)> = match need {
        Need::Read if !auth.allows(Scope::Read) => Some(if auth.allows(Scope::Registry) {
            (
                "This token only has the registry scope, which is for pushing and pulling images.",
                "Create a token with the read scope to use the API.",
            )
        } else {
            (
                "This token does not have the read scope.",
                "Create a token with the read scope.",
            )
        }),
        Need::Write if !auth.allows(Scope::Write) => Some((
            "This token is read-only: it does not have the write scope.",
            "Create a token with the write scope.",
        )),
        Need::Admin if !auth.user.is_admin() => {
            Some(("Only admins can do this.", "Ask an admin to do it for you."))
        }
        Need::Admin if !auth.allows(Scope::Admin) => Some((
            "This token does not have the admin scope.",
            "Create a token with the admin scope, or use the dashboard.",
        )),
        Need::Session if !auth.is_session() => Some((
            "This can only be done from a signed-in browser session, not with an API token.",
            "Open the dashboard and do it there.",
        )),
        Need::TokenCreator if !auth.is_session() && !auth.is_admin() => Some((
            "Tokens can only be created from a signed-in browser session, or by an admin's token with the admin scope.",
            "Run quark auth login, which signs in through the browser.",
        )),
        _ => None,
    };
    match refusal {
        Some((message, hint)) => Err(deny(state, parts, &auth, message, hint).await),
        None => Ok(auth),
    }
}

macro_rules! extractor {
    ($name:ident, $need:expr) => {
        impl FromRequestParts<AppState> for $name {
            type Rejection = AppError;

            async fn from_request_parts(
                parts: &mut Parts,
                state: &AppState,
            ) -> Result<Self, Self::Rejection> {
                require(parts, state, $need).await.map($name)
            }
        }
    };
}

extractor!(Reader, Need::Read);
extractor!(Writer, Need::Write);
extractor!(Admin, Need::Admin);
extractor!(SessionOnly, Need::Session);
extractor!(TokenCreator, Need::TokenCreator);
