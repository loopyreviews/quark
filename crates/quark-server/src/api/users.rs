//! Users: the directory, and the admin's management of accounts, roles, status, policy overrides
//! and invites. The last admin can never be demoted, disabled or deleted.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::routing::{get, post};
use chrono::Duration;
use quark_model::ids::validate_username;
use quark_model::{
    ApiError, AuditOutcome, CreateUser, CreatedUser, IdKind, Invite, Page, Role, UpdateUser, User,
    UserRef, UserStatus, Violation, new_id,
};
use quark_store::{InviteRow, NewInvite, NewUser, Tx, UserChanges, UserRow};
use serde::Deserialize;

use crate::api::page_limit;
use crate::auth::password::Passwords;
use crate::auth::{Admin, Reader, Writer, refuse, secrets};
use crate::error::{ApiResult, AppError, Body, Path, Query};
use crate::idempotency::idempotent;
use crate::state::AppState;

/// How long an invite link works.
pub const INVITE_TTL: Duration = Duration::days(7);

pub fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/directory", get(directory))
        .route(
            "/users",
            post(create)
                .route_layer(from_fn_with_state(state.clone(), idempotent))
                .get(list),
        )
        .route(
            "/users/{username}",
            get(get_user).patch(update).delete(remove),
        )
        .route("/users/{username}/invite", post(invite))
}

/// The username rules of the model, as a violation of `field`.
///
/// A name whose namespace would be the one this server itself runs in is refused as well. The
/// cluster adapter would never hand that namespace to a user's work, so the account could not
/// run anything; better to say so before it exists.
pub fn check_username(field: &str, username: &str, own_namespace: &str) -> Option<Violation> {
    if let Err(e) = validate_username(username) {
        return Some(Violation::new(
            field,
            "invalid_username",
            format!(
                "The {e}. Use 2 to 24 lowercase letters, digits and hyphens, starting with a letter."
            ),
        ));
    }
    (quark_model::ids::user_namespace(username) == own_namespace).then(|| {
        Violation::new(
            field,
            "invalid_username",
            format!(
                "The username \"{username}\" is reserved here: its work would run in {own_namespace}, the namespace Quark itself runs in. Choose another."
            ),
        )
    })
}

/// An email address, trimmed; empty means none.
pub fn check_email(field: &str, email: Option<&str>) -> Result<Option<String>, Violation> {
    let Some(email) = email.map(str::trim).filter(|e| !e.is_empty()) else {
        return Ok(None);
    };
    let valid = email.len() <= 254
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        });
    if !valid {
        return Err(Violation::new(
            field,
            "invalid_email",
            format!("\"{email}\" is not an email address."),
        ));
    }
    Ok(Some(email.to_string()))
}

/// A display name, trimmed; the username when none is given.
pub fn check_display_name(
    field: &str,
    name: Option<&str>,
    username: &str,
) -> Result<String, Violation> {
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(username);
    if name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(Violation::new(
            field,
            "invalid_display_name",
            "Use a display name of at most 100 characters.",
        ));
    }
    Ok(name.to_string())
}

async fn directory(State(state): State<AppState>, _: Reader) -> ApiResult<Json<Vec<UserRef>>> {
    let users = state.store.active_users().await?;
    Ok(Json(users.iter().map(UserRow::to_ref).collect()))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    limit: Option<u32>,
    cursor: Option<String>,
}

async fn list(
    State(state): State<AppState>,
    _: Admin,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Page<User>>> {
    let limit = page_limit(q.limit)?;
    let rows = state.store.list_users(q.cursor.as_deref(), limit).await?;
    let next_cursor = (rows.len() == limit as usize)
        .then(|| rows.last().map(|u| u.username.clone()))
        .flatten();
    Ok(Json(Page {
        items: rows.iter().map(|u| state.user_view(u)).collect(),
        next_cursor,
    }))
}

/// Creates an invite for `user` inside `tx`, ending earlier ones, and returns it with its link.
async fn new_invite(
    state: &AppState,
    tx: &mut Tx,
    user: &UserRow,
    created_by: &str,
) -> ApiResult<(InviteRow, String)> {
    let now = state.now();
    let token = secrets::opaque();
    let row = tx
        .replace_invite(&NewInvite {
            id: new_id(IdKind::Invite),
            user_id: user.id.clone(),
            hash: secrets::hash(&token),
            created_by: created_by.into(),
            created_at: now,
            expires_at: now + INVITE_TTL,
        })
        .await?;
    Ok((row, state.config.link(&format!("/invite/{token}"))))
}

async fn create(
    State(state): State<AppState>,
    Admin(auth): Admin,
    Body(req): Body<CreateUser>,
) -> ApiResult<Json<CreatedUser>> {
    let now = state.now();
    let username = req.username.trim().to_string();
    let mut violations = Vec::new();
    violations.extend(check_username(
        "username",
        &username,
        &state.config.namespace,
    ));
    let email = check_email("email", req.email.as_deref()).unwrap_or_else(|v| {
        violations.push(v);
        None
    });
    let display_name = check_display_name("display_name", req.display_name.as_deref(), &username)
        .unwrap_or_else(|v| {
            violations.push(v);
            String::new()
        });
    if let Some(p) = &req.password
        && let Err(e) = Passwords::check("password", p)
    {
        violations.extend(e.violations);
    }
    if !violations.is_empty() {
        return Err(ApiError::validation(violations).into());
    }
    let password_hash = match &req.password {
        Some(p) => Some(state.passwords.hash(p).await?),
        None => None,
    };

    let mut tx = state.store.begin().await?;
    let inserted = tx
        .insert_user(&NewUser {
            id: new_id(IdKind::User),
            username: username.clone(),
            email: email.clone(),
            display_name,
            role: req.role,
            password_hash,
            overrides: req.overrides,
            now,
        })
        .await;
    let user = match inserted {
        Ok(u) => u,
        Err(e) => {
            return Err(match e.conflict_field() {
                Some("username") => {
                    ApiError::conflict(format!("The username \"{username}\" is already taken."))
                        .hint("Choose another username.")
                        .into()
                }
                Some("email") => ApiError::conflict(format!(
                    "Another user already has the email address {}.",
                    email.unwrap_or_default()
                ))
                .into(),
                _ => e.into(),
            });
        }
    };
    let invite_url = if req.password.is_none() {
        Some(new_invite(&state, &mut tx, &user, auth.username()).await?.1)
    } else {
        None
    };
    tx.commit().await?;

    state
        .audit(
            &auth.actor(),
            "user.create",
            Some(&user.username),
            AuditOutcome::Ok,
            format!(
                "{} created the {} {}{}.",
                auth.username(),
                user.role.as_str(),
                user.username,
                if invite_url.is_some() {
                    " and invited them"
                } else {
                    ""
                }
            ),
        )
        .await;
    state
        .hub
        .changed("users", Some(&user.id), Some(&user.username));
    Ok(Json(CreatedUser {
        user: state.user_view(&user),
        invite_url,
    }))
}

fn no_user(username: &str) -> AppError {
    ApiError::not_found(format!("user {username}")).into()
}

async fn get_user(
    State(state): State<AppState>,
    Reader(auth): Reader,
    Path(username): Path<String>,
) -> ApiResult<Json<User>> {
    if username != auth.username() && !auth.is_admin() {
        return Err(
            ApiError::forbidden("You can only look up your own account.")
                .hint("GET /directory lists everyone's name and role.")
                .into(),
        );
    }
    let user = state
        .store
        .user_by_username(&username)
        .await?
        .ok_or_else(|| no_user(&username))?;
    Ok(Json(state.user_view(&user)))
}

/// Refuses a change that would leave the platform without an active admin. Call it inside the
/// transaction that makes the change, so two such changes cannot both pass. It takes the
/// transaction and hands it back: on refusal it ends it before writing the audit entry, since
/// the audit log needs the one writer connection the transaction holds.
async fn keep_an_admin(
    state: &AppState,
    mut tx: Tx,
    target: &UserRow,
    actor: &crate::audit::Actor,
    action: &str,
    what: &str,
) -> ApiResult<Tx> {
    if !(target.is_admin() && target.is_active() && tx.count_active_admins().await? <= 1) {
        return Ok(tx);
    }
    tx.rollback().await?;
    state
        .audit(
            actor,
            action,
            Some(&target.username),
            AuditOutcome::Denied,
            format!(
                "{} could not {what} {}: they are the last admin.",
                actor.name, target.username
            ),
        )
        .await;
    Err(ApiError::conflict(format!(
        "{} is the last admin, so they cannot be {what}d.",
        target.username
    ))
    .hint("Make someone else an admin first.")
    .into())
}

async fn update(
    State(state): State<AppState>,
    Writer(auth): Writer,
    Path(username): Path<String>,
    Body(req): Body<UpdateUser>,
) -> ApiResult<Json<User>> {
    let is_self = username == auth.username();
    let is_admin = auth.is_admin();
    let route = "PATCH /api/v1/users/{username}";
    if !is_admin && !is_self {
        return Err(refuse(
            &state,
            &auth,
            route,
            "Only admins can change other people's accounts.",
            "Ask an admin to make the change.",
        )
        .await);
    }
    if !is_admin && (req.role.is_some() || req.status.is_some() || req.overrides.is_some()) {
        return Err(refuse(
            &state,
            &auth,
            route,
            "Only admins can change roles, status and policy overrides.",
            "You can change your own email and display name.",
        )
        .await);
    }

    let mut violations = Vec::new();
    let email = req
        .email
        .as_deref()
        .map(|e| check_email("email", Some(e)))
        .transpose()
        .unwrap_or_else(|v| {
            violations.push(v);
            None
        });
    let display_name = req
        .display_name
        .as_deref()
        .map(|d| check_display_name("display_name", Some(d), &username))
        .transpose()
        .unwrap_or_else(|v| {
            violations.push(v);
            None
        });
    if !violations.is_empty() {
        return Err(ApiError::validation(violations).into());
    }

    let now = state.now();
    let actor = auth.actor();
    let mut tx = state.store.begin().await?;
    let target = tx
        .user_by_username(&username)
        .await?
        .ok_or_else(|| no_user(&username))?;
    let demoted = req.role.is_some_and(|r| r != Role::Admin);
    let disabled = req.status == Some(UserStatus::Disabled);
    if demoted || disabled {
        let what = if demoted { "demote" } else { "disable" };
        tx = keep_an_admin(&state, tx, &target, &actor, "user.update", what).await?;
    }
    let changes = UserChanges {
        email: email.clone(),
        display_name: display_name.clone(),
        role: req.role,
        status: req.status,
        overrides: req.overrides.clone(),
    };
    let updated = match tx.update_user(&target.id, &changes, now).await {
        Ok(u) => u,
        Err(e) if e.conflict_field() == Some("email") => {
            return Err(ApiError::conflict("Another user already has that email address.").into());
        }
        Err(e) => return Err(e.into()),
    };
    let mut ended = 0;
    if updated.status == UserStatus::Disabled && target.status == UserStatus::Active {
        // Disabling signs them out everywhere at once; their tokens stop working because every
        // request checks the status.
        ended = tx.delete_user_sessions(&target.id, None).await?;
    }
    tx.commit().await?;

    let mut what = Vec::new();
    if email.is_some() {
        what.push("email".to_string());
    }
    if display_name.is_some() {
        what.push("display name".to_string());
    }
    if let Some(r) = req.role
        && r != target.role
    {
        what.push(format!(
            "role from {} to {}",
            target.role.as_str(),
            r.as_str()
        ));
    }
    if let Some(s) = req.status
        && s != target.status
    {
        what.push(match s {
            UserStatus::Active => "status to active".into(),
            UserStatus::Disabled => format!("status to disabled, ending {ended} sessions"),
        });
    }
    if req.overrides.is_some() {
        what.push("policy overrides".into());
    }
    let summary = if what.is_empty() {
        format!(
            "{} saved {} without changes.",
            auth.username(),
            updated.username
        )
    } else {
        format!(
            "{} changed {}'s {}.",
            auth.username(),
            updated.username,
            what.join(", ")
        )
    };
    state
        .audit(
            &actor,
            "user.update",
            Some(&updated.username),
            AuditOutcome::Ok,
            summary,
        )
        .await;
    state
        .hub
        .changed("users", Some(&updated.id), Some(&updated.username));
    Ok(Json(state.user_view(&updated)))
}

async fn invite(
    State(state): State<AppState>,
    Admin(auth): Admin,
    Path(username): Path<String>,
) -> ApiResult<Json<Invite>> {
    let mut tx = state.store.begin().await?;
    let user = tx
        .user_by_username(&username)
        .await?
        .ok_or_else(|| no_user(&username))?;
    let (row, url) = new_invite(&state, &mut tx, &user, auth.username()).await?;
    tx.commit().await?;
    state
        .audit(
            &auth.actor(),
            "user.invite",
            Some(&user.username),
            AuditOutcome::Ok,
            format!(
                "{} made a new link for {} to set a password, ending earlier ones.",
                auth.username(),
                user.username
            ),
        )
        .await;
    Ok(Json(row.to_invite(Some(url))))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteQuery {
    #[serde(default)]
    force: bool,
}

async fn remove(
    State(state): State<AppState>,
    Admin(auth): Admin,
    Path(username): Path<String>,
    Query(q): Query<DeleteQuery>,
) -> ApiResult<StatusCode> {
    let actor = auth.actor();
    let registry = crate::images::lock_owner(&state, &username, q.force).await?;
    let mut tx = state.store.begin().await?;
    let target = tx
        .user_by_username(&username)
        .await?
        .ok_or_else(|| no_user(&username))?;
    let mut tx = keep_an_admin(&state, tx, &target, &actor, "user.delete", "delete").await?;
    let work = tx.unfinished_work(&target.id).await?;
    if !work.is_empty() {
        let message = format!(
            "{} has {} unfinished job{} and {} live service{}.",
            target.username,
            work.jobs,
            if work.jobs == 1 { "" } else { "s" },
            work.services,
            if work.services == 1 { "" } else { "s" },
        );
        drop(tx);
        if !q.force {
            state
                .audit(
                    &actor,
                    "user.delete",
                    Some(&target.username),
                    AuditOutcome::Denied,
                    message.clone(),
                )
                .await;
            return Err(ApiError::conflict(message)
                .hint("Cancel their jobs and delete their services first, or delete with ?force=true to stop them.")
                .into());
        }
        // Stop everything first: the controllers stop the pods of ended rows, and the ledger
        // keeps nothing of a removed user.
        crate::work::ops::remove_user_work(&state, &actor, &target).await?;
        for job in state.store.unfinished_jobs_of(&target.id).await? {
            state.store.end_workload_pods(&job.id, state.now()).await?;
        }
        let again = state.store.begin().await?;
        tx = keep_an_admin(&state, again, &target, &actor, "user.delete", "delete").await?;
    }
    if let Some(locked) = &registry {
        locked.remove(&target.username).await?;
    }
    tx.delete_user(&target.id).await?;
    tx.commit().await?;
    if let Some(locked) = registry {
        locked.removed(&state, &actor, &target.username).await;
    }
    state
        .audit(
            &actor,
            "user.delete",
            Some(&target.username),
            AuditOutcome::Ok,
            format!("{} deleted the user {}.", auth.username(), target.username),
        )
        .await;
    state
        .hub
        .changed("users", Some(&target.id), Some(&target.username));
    // Whatever is left in their namespace goes with it.
    let (cluster, ns) = (
        state.cluster.clone(),
        quark_model::ids::user_namespace(&target.username),
    );
    tokio::spawn(async move {
        if let Err(e) = cluster.delete_namespace(&ns).await
            && !matches!(e, quark_kube::ClusterError::NotFound(_))
        {
            tracing::warn!(namespace = %ns, error = %e, "cannot delete a removed user's namespace");
        }
    });
    state.wake.all();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_checks() {
        assert!(check_username("username", "ada", "quark").is_none());
        let v = check_username("username", "Ada", "quark").unwrap();
        assert_eq!(v.code, "invalid_username");
        assert!(
            v.message.starts_with("The username \"Ada\""),
            "{}",
            v.message
        );
        assert!(check_username("username", "admin", "quark").is_some());
        // A server installed in quark-lab cannot have a user whose namespace is quark-lab.
        let v = check_username("username", "lab", "quark-lab").unwrap();
        assert!(v.message.contains("quark-lab"), "{}", v.message);
        assert!(check_username("username", "lab", "quark").is_none());

        assert_eq!(check_email("email", None).unwrap(), None);
        assert_eq!(check_email("email", Some("  ")).unwrap(), None);
        assert_eq!(
            check_email("email", Some(" ada@example.com "))
                .unwrap()
                .as_deref(),
            Some("ada@example.com")
        );
        for bad in ["ada", "@example.com", "ada@", "a b@example.com", "a@b@c"] {
            assert!(check_email("email", Some(bad)).is_err(), "{bad}");
        }

        assert_eq!(check_display_name("d", None, "ada").unwrap(), "ada");
        assert_eq!(
            check_display_name("d", Some(" Ada L "), "ada").unwrap(),
            "Ada L"
        );
        assert!(check_display_name("d", Some(&"x".repeat(101)), "ada").is_err());
    }
}
