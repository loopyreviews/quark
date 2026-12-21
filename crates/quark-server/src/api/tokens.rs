//! API tokens: listing, creating (the secret is shown once) and deleting.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::routing::{delete, post};
use chrono::{DateTime, Duration, Utc};
use quark_model::{
    ApiError, AuditOutcome, CreateToken, CreatedToken, IdKind, Page, Scope, Token, new_id,
};
use quark_store::{NewToken, StoreError, Tx, UserRow};
use serde::Deserialize;

use crate::api::{bad_cursor, invalid_field, page_limit};
use crate::auth::{Reader, TokenCreator, Writer, secrets};
use crate::error::{ApiResult, Body, Path, Query};
use crate::idempotency::idempotent;
use crate::state::AppState;

/// The longest a token may be made to last.
const MAX_LIFETIME: Duration = Duration::days(3650);

pub fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/tokens",
            post(create)
                .route_layer(from_fn_with_state(state.clone(), idempotent))
                .get(list),
        )
        .route("/tokens/{id}", delete(remove))
}

/// Scopes as asked for: read and write when none were named, each once, in a stable order.
pub fn normalize_scopes(mut scopes: Vec<Scope>) -> Vec<Scope> {
    if scopes.is_empty() {
        return vec![Scope::Read, Scope::Write];
    }
    scopes.sort();
    scopes.dedup();
    scopes
}

/// Creates a token for `user` inside `tx` and returns it with its secret. With `unique_name`, a
/// name the user already has gets a number (`laptop-2`) instead of being refused.
pub async fn mint(
    tx: &mut Tx,
    user: &UserRow,
    name: &str,
    scopes: Vec<Scope>,
    expires_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    unique_name: bool,
) -> Result<CreatedToken, StoreError> {
    let secret = secrets::api_token();
    let mut suffix = 1;
    for _ in 0..100 {
        let candidate = if suffix == 1 {
            name.to_string()
        } else {
            format!("{name}-{suffix}")
        };
        let stored = tx
            .insert_token(&NewToken {
                id: new_id(IdKind::Token),
                user_id: user.id.clone(),
                name: candidate,
                hash: secrets::hash(&secret),
                prefix: secrets::token_prefix(&secret),
                scopes: scopes.clone(),
                created_at: now,
                expires_at,
            })
            .await;
        match stored {
            Ok(row) => {
                return Ok(CreatedToken {
                    token: row.to_token(),
                    secret,
                });
            }
            Err(e) if unique_name && e.conflict_field() == Some("name") => suffix += 1,
            // An id clash (fifty random bits) is astronomically rare; drawing again is enough.
            Err(e) if e.conflict_field() == Some("id") => {}
            Err(e) => return Err(e),
        }
    }
    Err(StoreError::Conflict {
        field: "name".into(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    limit: Option<u32>,
    cursor: Option<String>,
}

/// `<created_at ms>.<id>` of the last token of a page.
fn parse_cursor(c: &str) -> Option<(DateTime<Utc>, String)> {
    let (ms, id) = c.split_once('.')?;
    let at = DateTime::from_timestamp_millis(ms.parse().ok()?)?;
    Some((at, id.to_string()))
}

async fn list(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Page<Token>>> {
    let limit = page_limit(q.limit)?;
    let before = q
        .cursor
        .as_deref()
        .map(|c| parse_cursor(c).ok_or_else(bad_cursor))
        .transpose()?;
    let rows = state
        .store
        .user_tokens(
            &auth.user.id,
            before.as_ref().map(|(t, id)| (*t, id.as_str())),
            limit,
        )
        .await?;
    let next_cursor = (rows.len() == limit as usize)
        .then(|| {
            rows.last()
                .map(|t| format!("{}.{}", t.created_at.timestamp_millis(), t.id))
        })
        .flatten();
    let items = rows
        .iter()
        .map(|r| {
            let mut t = r.to_token();
            t.last_used_at = state.token_use.get(&t.id).max(t.last_used_at);
            t
        })
        .collect();
    Ok(Json(Page { items, next_cursor }))
}

fn check_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(invalid_field(
            "name",
            "invalid_token_name",
            "Name the token in 1 to 64 characters, like laptop or ci.",
        ));
    }
    Ok(name.to_string())
}

async fn create(
    State(state): State<AppState>,
    TokenCreator(auth): TokenCreator,
    Body(req): Body<CreateToken>,
) -> ApiResult<Json<CreatedToken>> {
    let now = state.now();
    let name = check_name(&req.name)?;
    let scopes = normalize_scopes(req.scopes);
    if scopes.contains(&Scope::Admin) && !auth.user.is_admin() {
        return Err(invalid_field(
            "scopes",
            "scope_not_allowed",
            "Only admins can create tokens with the admin scope.",
        ));
    }
    let expires_at = match req.expires_in {
        None => None,
        Some(d) if d.secs() == 0 => {
            return Err(invalid_field(
                "expires_in",
                "invalid_lifetime",
                "A token must last longer than zero seconds. Leave expires_in out for one that does not expire.",
            ));
        }
        Some(d) if d.secs() > MAX_LIFETIME.num_seconds() as u64 => {
            return Err(invalid_field(
                "expires_in",
                "invalid_lifetime",
                "A token can last at most ten years. Leave expires_in out for one that does not expire.",
            ));
        }
        Some(d) => Some(now + Duration::seconds(d.secs() as i64)),
    };

    let mut tx = state.store.begin().await?;
    let created = match mint(&mut tx, &auth.user, &name, scopes, expires_at, now, false).await {
        Ok(c) => c,
        Err(e) if e.conflict_field() == Some("name") => {
            return Err(
                ApiError::conflict(format!("You already have a token called \"{name}\"."))
                    .hint("Choose another name, or delete the old token first.")
                    .into(),
            );
        }
        Err(e) => return Err(e.into()),
    };
    tx.commit().await?;
    state
        .audit(
            &auth.actor(),
            "token.create",
            Some(&created.token.id),
            AuditOutcome::Ok,
            format!(
                "{} created the token \"{}\" with {}.",
                auth.username(),
                created.token.name,
                created
                    .token
                    .scopes
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
        .await;
    Ok(Json(created))
}

async fn remove(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let token = state.store.token_by_id(&id).await?;
    // Someone else's token is "not found" rather than "forbidden": its id says nothing to them.
    let token = token
        .filter(|t| t.user_id == auth.user.id || auth.is_admin())
        .ok_or_else(|| ApiError::not_found(format!("token {id}")))?;
    state.store.delete_token(&token.id).await?;
    state.token_use.forget(&token.id);
    let owner = if token.user_id == auth.user.id {
        "their".to_string()
    } else {
        state
            .store
            .user_by_id(&token.user_id)
            .await?
            .map(|u| format!("{}'s", u.username))
            .unwrap_or_else(|| "a".into())
    };
    state
        .audit(
            &auth.actor(),
            "token.delete",
            Some(&token.id),
            AuditOutcome::Ok,
            format!(
                "{} deleted {owner} token \"{}\".",
                auth.username(),
                token.name
            ),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}
