//! The API under `/api/v1`. Each area is a module with a `routes()` function; [`routes`] merges
//! them. A new area is a new module and one line here.

use axum::Router;
use quark_model::{ApiError, PAGE_DEFAULT, PAGE_MAX};

use crate::error::AppError;
use crate::state::AppState;

pub mod auth;
pub mod avatars;
pub mod compute;
pub mod jobs;
pub mod mail;
pub mod pipelines;
pub mod platform;
pub mod resources;
pub mod services;
pub mod tokens;
pub mod users;

/// Every API route, relative to `/api/v1`.
pub fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .merge(platform::routes())
        .merge(auth::routes())
        .merge(tokens::routes(state))
        .merge(users::routes(state))
        .merge(avatars::routes())
        .merge(mail::routes())
        .merge(jobs::routes(state))
        .merge(services::routes(state))
        .merge(pipelines::routes(state))
        .merge(compute::routes())
        .merge(resources::routes())
}

/// `?dry_run=true`.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
pub struct DryRun {
    #[serde(default)]
    pub dry_run: bool,
}

/// A cursor for a list ordered newest first by `(time, id)`.
pub fn time_cursor(at: chrono::DateTime<chrono::Utc>, id: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(format!("{}|{id}", at.timestamp_millis()))
}

/// The `(time, id)` a [`time_cursor`] stands for.
pub fn parse_time_cursor(
    cursor: &str,
) -> Result<(chrono::DateTime<chrono::Utc>, String), AppError> {
    use base64::Engine as _;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| bad_cursor())?;
    let text = String::from_utf8(raw).map_err(|_| bad_cursor())?;
    let (ms, id) = text.split_once('|').ok_or_else(bad_cursor)?;
    let ms: i64 = ms.parse().map_err(|_| bad_cursor())?;
    let at = chrono::DateTime::from_timestamp_millis(ms).ok_or_else(bad_cursor)?;
    Ok((at, id.to_string()))
}

/// The pairs of a query string, repeated keys included.
pub fn query_pairs(query: Option<&str>) -> Vec<(String, String)> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .into_owned()
        .collect()
}

/// A `true`/`false` query value.
pub fn query_bool(field: &str, value: &str) -> Result<bool, AppError> {
    match value {
        "true" | "1" | "" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(invalid_field(
            field,
            "invalid",
            format!("{field} must be true or false."),
        )),
    }
}

/// Refuses a caller who neither owns the thing nor is an admin.
pub async fn owner_or_admin(
    state: &AppState,
    auth: &crate::auth::Auth,
    owner_id: &str,
    target: &str,
    what: &str,
) -> Result<(), AppError> {
    if auth.is_admin() || auth.user.id == owner_id {
        return Ok(());
    }
    Err(crate::auth::refuse(
        state,
        auth,
        target,
        &format!("That {what} belongs to someone else."),
        "Only its owner or an admin can do that.",
    )
    .await)
}

/// Whose things to list: the caller's by default, `user=` for an admin (or for anyone when
/// `open` says the list is public), everyone's with `all=true` under the same rule.
pub async fn list_scope(
    state: &AppState,
    auth: &crate::auth::Auth,
    user: Option<&str>,
    all: bool,
    open: bool,
) -> Result<Option<quark_store::UserRow>, AppError> {
    if all {
        if open || auth.is_admin() {
            return Ok(None);
        }
        return Err(ApiError::forbidden("Only admins can list everyone's.")
            .hint("Leave out all=true to list your own.")
            .into());
    }
    match user {
        Some(name) if name != auth.user.username => {
            if !(open || auth.is_admin()) {
                return Err(ApiError::forbidden("Only admins can list another user's.")
                    .hint("Leave out user= to list your own.")
                    .into());
            }
            let row = state
                .store
                .user_by_username(name)
                .await?
                .ok_or_else(|| AppError::from(ApiError::not_found(format!("user {name}"))))?;
            Ok(Some(row))
        }
        _ => Ok(Some(auth.user.clone())),
    }
}

/// A page size from `?limit=`, checked.
pub fn page_limit(limit: Option<u32>) -> Result<u32, AppError> {
    match limit {
        None => Ok(PAGE_DEFAULT),
        Some(n) if (1..=PAGE_MAX).contains(&n) => Ok(n),
        Some(_) => {
            Err(ApiError::invalid(format!("limit must be between 1 and {PAGE_MAX}.")).into())
        }
    }
}

/// The error for a cursor this server did not hand out.
pub fn bad_cursor() -> AppError {
    ApiError::invalid("The cursor is not one this list handed out.")
        .hint("Pass next_cursor from the previous page unchanged, or leave it out to start over.")
        .into()
}

/// Validation failure on one field.
pub fn invalid_field(field: &str, code: &str, message: impl Into<String>) -> AppError {
    ApiError::validation(vec![quark_model::Violation::new(field, code, message)]).into()
}

/// The first letter of a sentence in upper case, for messages built from model errors.
pub fn sentence(s: &str) -> String {
    let mut c = s.chars();
    let mut out: String = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    };
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}
