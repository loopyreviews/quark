//! The API under `/api/v1`. Each area is a module with a `routes()` function; [`routes`] merges
//! them. A new area is a new module and one line here.

use axum::Router;
use quark_model::{ApiError, PAGE_DEFAULT, PAGE_MAX};

use crate::error::AppError;
use crate::state::AppState;

pub mod auth;
pub mod platform;
pub mod tokens;
pub mod users;

/// Every API route, relative to `/api/v1`.
pub fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .merge(platform::routes())
        .merge(auth::routes())
        .merge(tokens::routes(state))
        .merge(users::routes(state))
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
