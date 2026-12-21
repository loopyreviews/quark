//! Users: accounts, roles, status, password hashes and policy overrides.

use chrono::{DateTime, Utc};
use quark_model::{Policy, PolicyPatch, Role, User, UserRef, UserStatus};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::{Result, StoreError, dt, from_json, ms, opt_dt, to_json};

/// A user as stored, with what the API never shows (the password hash).
#[derive(Clone, PartialEq)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub email: Option<String>,
    /// The address is known to be theirs: an admin set it, or a link mailed to it was opened.
    pub email_confirmed: bool,
    pub display_name: String,
    pub role: Role,
    pub status: UserStatus,
    /// The argon2id PHC string. `None` until an invite is accepted.
    pub password_hash: Option<String>,
    pub overrides: PolicyPatch,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// The version of their profile picture, when they have one.
    pub avatar: Option<String>,
}

impl std::fmt::Debug for UserRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserRow")
            .field("id", &self.id)
            .field("username", &self.username)
            .field("role", &self.role)
            .field("status", &self.status)
            .field("has_password", &self.password_hash.is_some())
            .finish_non_exhaustive()
    }
}

impl UserRow {
    pub fn is_active(&self) -> bool {
        self.status == UserStatus::Active
    }

    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }

    /// The user as the API returns them. `role_policy` is their role's policy from the settings;
    /// the user's overrides are applied to it here.
    pub fn to_user(&self, role_policy: &Policy) -> User {
        User {
            id: self.id.clone(),
            username: self.username.clone(),
            email: self.email.clone(),
            email_confirmed: self.email.is_some() && self.email_confirmed,
            display_name: self.display_name.clone(),
            avatar_url: self.avatar_url(),
            role: self.role,
            status: self.status,
            policy: role_policy.with(&self.overrides),
            overrides: self.overrides.clone(),
            created_at: self.created_at,
            last_seen_at: self.last_seen_at,
        }
    }

    pub fn to_ref(&self) -> UserRef {
        UserRef {
            username: self.username.clone(),
            display_name: self.display_name.clone(),
            avatar_url: self.avatar_url(),
            role: self.role,
        }
    }

    /// Where their profile picture is served, when they have one.
    pub fn avatar_url(&self) -> Option<String> {
        self.avatar
            .as_deref()
            .map(|v| quark_model::avatar_url(&self.username, v))
    }
}

/// A user to create. Validation (username rules, password length) is the caller's.
#[derive(Clone)]
pub struct NewUser {
    pub id: String,
    pub username: String,
    pub email: Option<String>,
    /// Whether `email` is known to be theirs (an admin set it).
    pub email_confirmed: bool,
    pub display_name: String,
    pub role: Role,
    pub password_hash: Option<String>,
    pub overrides: PolicyPatch,
    pub now: DateTime<Utc>,
}

/// Changes to a user. `None` leaves a field alone; `email: Some(None)` clears the email.
#[derive(Clone, Debug, Default)]
pub struct UserChanges {
    pub email: Option<Option<String>>,
    /// Whether the address is confirmed. Left alone, a changed address is unconfirmed.
    pub email_confirmed: Option<bool>,
    pub display_name: Option<String>,
    pub role: Option<Role>,
    pub status: Option<UserStatus>,
    pub overrides: Option<PolicyPatch>,
}

/// A user's work that is not finished, which stands in the way of deleting them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnfinishedWork {
    pub jobs: u64,
    pub services: u64,
}

impl UnfinishedWork {
    pub fn is_empty(&self) -> bool {
        self.jobs == 0 && self.services == 0
    }
}

pub(crate) fn status_str(s: UserStatus) -> &'static str {
    match s {
        UserStatus::Active => "active",
        UserStatus::Disabled => "disabled",
    }
}

fn parse_status(s: &str) -> Result<UserStatus> {
    match s {
        "active" => Ok(UserStatus::Active),
        "disabled" => Ok(UserStatus::Disabled),
        other => Err(StoreError::Corrupt(format!("user status {other:?}"))),
    }
}

/// The columns of `users`, in the order [`user_from_row`] reads them, from a table aliased `u`. The
/// last is the version of their picture, which the queries of jobs, services and controls select
/// the same way for their owners.
pub(crate) const USER_COLUMNS: &str = "u.id, u.username, u.email, u.display_name, u.role, u.status, \
     u.password_hash, u.overrides, u.created_at, u.updated_at, u.last_seen_at, u.email_confirmed, \
     (SELECT a.version FROM avatars a WHERE a.user_id = u.id)";

/// Reads a user from a row that selected [`USER_COLUMNS`] (with any columns before them).
pub(crate) fn user_from_row(r: &SqliteRow, offset: usize) -> Result<UserRow> {
    let role: String = r.try_get(offset + 4)?;
    let status: String = r.try_get(offset + 5)?;
    let overrides: String = r.try_get(offset + 7)?;
    Ok(UserRow {
        id: r.try_get(offset)?,
        username: r.try_get(offset + 1)?,
        email: r.try_get(offset + 2)?,
        display_name: r.try_get(offset + 3)?,
        role: role
            .parse()
            .map_err(|e: String| StoreError::Corrupt(format!("user role: {e}")))?,
        status: parse_status(&status)?,
        password_hash: r.try_get(offset + 6)?,
        overrides: from_json("user overrides", &overrides)?,
        created_at: dt(r.try_get(offset + 8)?)?,
        updated_at: dt(r.try_get(offset + 9)?)?,
        last_seen_at: opt_dt(r.try_get(offset + 10)?)?,
        email_confirmed: r.try_get::<i64, _>(offset + 11)? != 0,
        avatar: r.try_get(offset + 12)?,
    })
}

async fn insert(c: &mut SqliteConnection, u: &NewUser) -> Result<UserRow> {
    sqlx::query(
        "INSERT INTO users (id, username, email, display_name, role, status, password_hash, \
         overrides, created_at, updated_at, email_confirmed) \
         VALUES (?, ?, ?, ?, ?, 'active', ?, ?, ?, ?, ?)",
    )
    .bind(&u.id)
    .bind(&u.username)
    .bind(&u.email)
    .bind(&u.display_name)
    .bind(u.role.as_str())
    .bind(&u.password_hash)
    .bind(to_json(&u.overrides))
    .bind(ms(u.now))
    .bind(ms(u.now))
    .bind(u.email.is_some() && u.email_confirmed)
    .execute(&mut *c)
    .await?;
    by_id(c, &u.id).await?.ok_or(StoreError::NotFound("user"))
}

async fn by_id(c: &mut SqliteConnection, id: &str) -> Result<Option<UserRow>> {
    let sql = sqlx::AssertSqlSafe(format!("SELECT {USER_COLUMNS} FROM users u WHERE u.id = ?"));
    let row = sqlx::query(sql).bind(id).fetch_optional(c).await?;
    row.map(|r| user_from_row(&r, 0)).transpose()
}

async fn by_username(c: &mut SqliteConnection, username: &str) -> Result<Option<UserRow>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM users u WHERE u.username = ?"
    ));
    let row = sqlx::query(sql).bind(username).fetch_optional(c).await?;
    row.map(|r| user_from_row(&r, 0)).transpose()
}

async fn by_login(c: &mut SqliteConnection, login: &str) -> Result<Option<UserRow>> {
    // A username never contains '@', so the two lookups cannot both match different users.
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM users u WHERE u.username = ? OR u.email = ? COLLATE NOCASE \
         ORDER BY u.username = ? DESC LIMIT 1"
    ));
    let row = sqlx::query(sql)
        .bind(login)
        .bind(login)
        .bind(login)
        .fetch_optional(c)
        .await?;
    row.map(|r| user_from_row(&r, 0)).transpose()
}

async fn list(c: &mut SqliteConnection, after: Option<&str>, limit: u32) -> Result<Vec<UserRow>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM users u WHERE u.username > ? ORDER BY u.username LIMIT ?"
    ));
    let rows = sqlx::query(sql)
        .bind(after.unwrap_or(""))
        .bind(i64::from(limit))
        .fetch_all(c)
        .await?;
    rows.iter().map(|r| user_from_row(r, 0)).collect()
}

async fn active(c: &mut SqliteConnection) -> Result<Vec<UserRow>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM users u WHERE u.status = 'active' ORDER BY u.username"
    ));
    let rows = sqlx::query(sql).fetch_all(c).await?;
    rows.iter().map(|r| user_from_row(r, 0)).collect()
}

async fn update(
    c: &mut SqliteConnection,
    id: &str,
    ch: &UserChanges,
    now: DateTime<Utc>,
) -> Result<UserRow> {
    let current = by_id(c, id).await?.ok_or(StoreError::NotFound("user"))?;
    let email = match &ch.email {
        Some(e) => e.clone(),
        None => current.email.clone(),
    };
    let same_address = match (&email, &current.email) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    let confirmed = email.is_some()
        && ch
            .email_confirmed
            .unwrap_or(same_address && current.email_confirmed);
    sqlx::query(
        "UPDATE users SET email = ?, display_name = ?, role = ?, status = ?, overrides = ?, \
         updated_at = ?, email_confirmed = ? WHERE id = ?",
    )
    .bind(email)
    .bind(ch.display_name.as_ref().unwrap_or(&current.display_name))
    .bind(ch.role.unwrap_or(current.role).as_str())
    .bind(status_str(ch.status.unwrap_or(current.status)))
    .bind(to_json(ch.overrides.as_ref().unwrap_or(&current.overrides)))
    .bind(ms(now))
    .bind(confirmed)
    .bind(id)
    .execute(&mut *c)
    .await?;
    by_id(c, id).await?.ok_or(StoreError::NotFound("user"))
}

async fn set_password(
    c: &mut SqliteConnection,
    id: &str,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let done = sqlx::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
        .bind(hash)
        .bind(ms(now))
        .bind(id)
        .execute(c)
        .await?;
    if done.rows_affected() == 0 {
        return Err(StoreError::NotFound("user"));
    }
    Ok(())
}

async fn delete(c: &mut SqliteConnection, id: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(c)
        .await?;
    Ok(done.rows_affected() > 0)
}

async fn count_active_admins(c: &mut SqliteConnection) -> Result<u64> {
    let (n,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM users WHERE role = 'admin' AND status = 'active'")
            .fetch_one(c)
            .await?;
    Ok(n.max(0) as u64)
}

async fn touch_seen(c: &mut SqliteConnection, id: &str, at: DateTime<Utc>) -> Result<()> {
    // Never move it backwards: token use is flushed in batches that can arrive late.
    sqlx::query(
        "UPDATE users SET last_seen_at = ? WHERE id = ? AND (last_seen_at IS NULL OR last_seen_at < ?)",
    )
    .bind(ms(at))
    .bind(id)
    .bind(ms(at))
    .execute(c)
    .await?;
    Ok(())
}

async fn unfinished_work(c: &mut SqliteConnection, user_id: &str) -> Result<UnfinishedWork> {
    let (jobs,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM jobs WHERE user_id = ? \
         AND state NOT IN ('succeeded', 'failed', 'timed_out', 'cancelled')",
    )
    .bind(user_id)
    .fetch_one(&mut *c)
    .await?;
    let (services,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM services WHERE user_id = ? AND deleted_at IS NULL")
            .bind(user_id)
            .fetch_one(c)
            .await?;
    Ok(UnfinishedWork {
        jobs: jobs.max(0) as u64,
        services: services.max(0) as u64,
    })
}

writes! {
    /// Creates a user. A taken username or email is a [`StoreError::Conflict`] naming it.
    fn insert_user(user: &NewUser) -> UserRow = insert;
    /// Applies `changes` and returns the user as they are now.
    fn update_user(id: &str, changes: &UserChanges, now: DateTime<Utc>) -> UserRow = update;
    fn set_password_hash(id: &str, hash: &str, now: DateTime<Utc>) -> () = set_password;
    /// Deletes a user and, by cascade, their sessions, tokens, invites and records. False when
    /// there was no such user.
    fn delete_user(id: &str) -> bool = delete;
    /// Records that the user was seen at `at`, unless a later time is already recorded.
    fn touch_user_seen(id: &str, at: DateTime<Utc>) -> () = touch_seen;
}

reads! {
    fn user_by_id(id: &str) -> Option<UserRow> = by_id;
    fn user_by_username(username: &str) -> Option<UserRow> = by_username;
    /// Finds a user by username or, ignoring case, by email.
    fn user_by_login(login: &str) -> Option<UserRow> = by_login;
    /// Users in username order, after `after` when given.
    fn list_users(after: Option<&str>, limit: u32) -> Vec<UserRow> = list;
    /// Every active user, in username order.
    fn active_users() -> Vec<UserRow> = active;
    /// Admins whose account is active. Setup is required while this is zero.
    fn count_active_admins() -> u64 = count_active_admins;
    /// Jobs that have not finished and services that have not been deleted.
    fn unfinished_work(user_id: &str) -> UnfinishedWork = unfinished_work;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::{Store, StoreError};
    use quark_model::{IdKind, new_id};

    pub fn new_user(username: &str, role: Role) -> NewUser {
        NewUser {
            id: new_id(IdKind::User),
            username: username.into(),
            email: Some(format!("{username}@example.com")),
            email_confirmed: true,
            display_name: username.to_uppercase(),
            role,
            password_hash: Some("$argon2id$fake".into()),
            overrides: PolicyPatch::default(),
            now: t0(),
        }
    }

    pub async fn user(s: &Store, username: &str, role: Role) -> UserRow {
        s.insert_user(&new_user(username, role)).await.unwrap()
    }

    #[tokio::test]
    async fn create_and_find() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        assert_eq!(ada.username, "ada");
        assert_eq!(ada.status, UserStatus::Active);
        assert_eq!(ada.created_at, t0());
        assert_eq!(s.user_by_id(&ada.id).await.unwrap().unwrap(), ada);
        assert_eq!(s.user_by_username("ada").await.unwrap().unwrap(), ada);
        assert_eq!(s.user_by_login("ada").await.unwrap().unwrap(), ada);
        assert_eq!(
            s.user_by_login("ADA@Example.com").await.unwrap().unwrap(),
            ada,
            "emails match without case"
        );
        assert!(s.user_by_login("nobody").await.unwrap().is_none());
        assert!(s.user_by_id("u-nothing").await.unwrap().is_none());
        assert!(
            !format!("{ada:?}").contains("argon2"),
            "debug hides the hash"
        );
    }

    #[tokio::test]
    async fn conflicts_name_the_field() {
        let s = store().await;
        user(&s, "ada", Role::Admin).await;
        let mut dup = new_user("ada", Role::Member);
        dup.email = None;
        let e = s.insert_user(&dup).await.unwrap_err();
        assert_eq!(e.conflict_field(), Some("username"));

        let mut other = new_user("grace", Role::Member);
        other.email = Some("ADA@example.com".into());
        let e = s.insert_user(&other).await.unwrap_err();
        assert_eq!(e.conflict_field(), Some("email"));

        let mut same_id = new_user("linus", Role::Member);
        same_id.id = s.user_by_username("ada").await.unwrap().unwrap().id;
        let e = s.insert_user(&same_id).await.unwrap_err();
        assert_eq!(e.conflict_field(), Some("id"));
    }

    #[tokio::test]
    async fn concurrent_creates_of_one_name_make_one_user() {
        let s = store().await;
        let mut tasks = Vec::new();
        for _ in 0..16 {
            let s = s.clone();
            tasks.push(tokio::spawn(async move {
                let mut u = new_user("grace", Role::Member);
                u.email = None;
                s.insert_user(&u).await
            }));
        }
        let mut ok = 0;
        for t in tasks {
            match t.await.unwrap() {
                Ok(_) => ok += 1,
                Err(StoreError::Conflict { field }) => assert_eq!(field, "username"),
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(ok, 1);
    }

    #[tokio::test]
    async fn update_changes_only_what_is_given() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        let patch: PolicyPatch = serde_json::from_str(r#"{"max_gpu": 4}"#).unwrap();
        let u = s
            .update_user(
                &g.id,
                &UserChanges {
                    role: Some(Role::Admin),
                    overrides: Some(patch.clone()),
                    ..Default::default()
                },
                at(60),
            )
            .await
            .unwrap();
        assert_eq!(u.role, Role::Admin);
        assert_eq!(u.overrides, patch);
        assert_eq!(u.email, g.email);
        assert_eq!(u.display_name, g.display_name);
        assert_eq!(u.updated_at, at(60));

        let u = s
            .update_user(
                &g.id,
                &UserChanges {
                    email: Some(None),
                    status: Some(UserStatus::Disabled),
                    display_name: Some("Grace H".into()),
                    ..Default::default()
                },
                at(61),
            )
            .await
            .unwrap();
        assert_eq!(u.email, None);
        assert_eq!(u.status, UserStatus::Disabled);
        assert_eq!(u.display_name, "Grace H");

        let e = s
            .update_user("u-missing", &UserChanges::default(), at(62))
            .await
            .unwrap_err();
        assert!(matches!(e, StoreError::NotFound("user")));
    }

    #[tokio::test]
    async fn a_new_address_is_unconfirmed_unless_said_otherwise() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        assert!(g.email_confirmed);
        let set = |email: &str, confirmed: Option<bool>| UserChanges {
            email: Some(Some(email.into())),
            email_confirmed: confirmed,
            ..Default::default()
        };
        let u = s
            .update_user(&g.id, &set("GRACE@example.com", None), at(1))
            .await
            .unwrap();
        assert!(
            u.email_confirmed,
            "the same address, in another case, stays confirmed"
        );
        let u = s
            .update_user(&g.id, &set("grace@new.example.com", None), at(2))
            .await
            .unwrap();
        assert!(!u.email_confirmed);
        assert!(
            !u.to_user(&Policy::default_for(Role::Member))
                .email_confirmed
        );
        let u = s
            .update_user(&g.id, &set("grace@new.example.com", Some(true)), at(3))
            .await
            .unwrap();
        assert!(u.email_confirmed);
        let u = s
            .update_user(
                &g.id,
                &UserChanges {
                    display_name: Some("G".into()),
                    ..Default::default()
                },
                at(4),
            )
            .await
            .unwrap();
        assert!(u.email_confirmed, "other changes leave it alone");
        let u = s
            .update_user(
                &g.id,
                &UserChanges {
                    email: Some(None),
                    email_confirmed: Some(true),
                    ..Default::default()
                },
                at(5),
            )
            .await
            .unwrap();
        assert!(!u.email_confirmed, "no address is never confirmed");
    }

    #[tokio::test]
    async fn update_to_a_taken_email_conflicts() {
        let s = store().await;
        user(&s, "ada", Role::Admin).await;
        let g = user(&s, "grace", Role::Member).await;
        let e = s
            .update_user(
                &g.id,
                &UserChanges {
                    email: Some(Some("ada@example.com".into())),
                    ..Default::default()
                },
                at(1),
            )
            .await
            .unwrap_err();
        assert_eq!(e.conflict_field(), Some("email"));
    }

    #[tokio::test]
    async fn effective_policy_applies_overrides() {
        let s = store().await;
        let mut nu = new_user("grace", Role::Member);
        nu.overrides = serde_json::from_str(r#"{"cu_weekly": null, "max_gpu": 2}"#).unwrap();
        let g = s.insert_user(&nu).await.unwrap();
        let user = g.to_user(&Policy::default_for(Role::Member));
        assert_eq!(user.policy.max_gpu, 2);
        assert_eq!(user.policy.cu_weekly, None);
        assert_eq!(user.overrides, nu.overrides);
        assert_eq!(g.to_ref().display_name, "GRACE");
    }

    #[tokio::test]
    async fn list_pages_and_active() {
        let s = store().await;
        for name in ["linus", "ada", "grace"] {
            user(&s, name, Role::Member).await;
        }
        let first = s.list_users(None, 2).await.unwrap();
        assert_eq!(
            first
                .iter()
                .map(|u| u.username.as_str())
                .collect::<Vec<_>>(),
            ["ada", "grace"]
        );
        let rest = s.list_users(Some("grace"), 2).await.unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].username, "linus");

        let g = s.user_by_username("grace").await.unwrap().unwrap();
        s.update_user(
            &g.id,
            &UserChanges {
                status: Some(UserStatus::Disabled),
                ..Default::default()
            },
            at(1),
        )
        .await
        .unwrap();
        let names: Vec<_> = s
            .active_users()
            .await
            .unwrap()
            .into_iter()
            .map(|u| u.username)
            .collect();
        assert_eq!(names, ["ada", "linus"]);
    }

    #[tokio::test]
    async fn admins_are_counted_when_active() {
        let s = store().await;
        assert_eq!(s.count_active_admins().await.unwrap(), 0);
        let a = user(&s, "ada", Role::Admin).await;
        user(&s, "grace", Role::Admin).await;
        user(&s, "linus", Role::Member).await;
        assert_eq!(s.count_active_admins().await.unwrap(), 2);
        s.update_user(
            &a.id,
            &UserChanges {
                status: Some(UserStatus::Disabled),
                ..Default::default()
            },
            at(1),
        )
        .await
        .unwrap();
        assert_eq!(s.count_active_admins().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn password_delete_and_seen() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        s.set_password_hash(&g.id, "$argon2id$new", at(5))
            .await
            .unwrap();
        let u = s.user_by_id(&g.id).await.unwrap().unwrap();
        assert_eq!(u.password_hash.as_deref(), Some("$argon2id$new"));
        assert!(matches!(
            s.set_password_hash("u-missing", "x", at(5)).await,
            Err(StoreError::NotFound("user"))
        ));

        s.touch_user_seen(&g.id, at(100)).await.unwrap();
        s.touch_user_seen(&g.id, at(50)).await.unwrap();
        let u = s.user_by_id(&g.id).await.unwrap().unwrap();
        assert_eq!(u.last_seen_at, Some(at(100)), "never moves backwards");

        assert_eq!(
            s.unfinished_work(&g.id).await.unwrap(),
            UnfinishedWork::default()
        );
        assert!(s.delete_user(&g.id).await.unwrap());
        assert!(!s.delete_user(&g.id).await.unwrap());
        assert!(s.user_by_id(&g.id).await.unwrap().is_none());
    }
}
