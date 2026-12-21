//! Browser sessions. The cookie's value is never stored, only its SHA-256.

use chrono::{DateTime, Utc};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::users::{USER_COLUMNS, UserRow, user_from_row};
use crate::{Result, dt, ms};

#[derive(Clone)]
pub struct NewSession {
    /// SHA-256 of the cookie value, hex.
    pub hash: String,
    pub user_id: String,
    /// The CSRF value the readable cookie carries; unsafe requests must echo it.
    pub csrf: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Clone, PartialEq)]
pub struct SessionRow {
    pub hash: String,
    pub user_id: String,
    pub csrf: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

impl std::fmt::Debug for SessionRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRow")
            .field("user_id", &self.user_id)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

const SESSION_COLUMNS: &str =
    "s.hash, s.user_id, s.csrf, s.created_at, s.expires_at, s.last_seen_at, s.ip, s.user_agent";

fn session_from_row(r: &SqliteRow) -> Result<SessionRow> {
    Ok(SessionRow {
        hash: r.try_get(0)?,
        user_id: r.try_get(1)?,
        csrf: r.try_get(2)?,
        created_at: dt(r.try_get(3)?)?,
        expires_at: dt(r.try_get(4)?)?,
        last_seen_at: dt(r.try_get(5)?)?,
        ip: r.try_get(6)?,
        user_agent: r.try_get(7)?,
    })
}

async fn insert(c: &mut SqliteConnection, s: &NewSession) -> Result<()> {
    sqlx::query(
        "INSERT INTO sessions (hash, user_id, csrf, created_at, expires_at, last_seen_at, ip, \
         user_agent) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&s.hash)
    .bind(&s.user_id)
    .bind(&s.csrf)
    .bind(ms(s.created_at))
    .bind(ms(s.expires_at))
    .bind(ms(s.created_at))
    .bind(&s.ip)
    .bind(&s.user_agent)
    .execute(c)
    .await?;
    Ok(())
}

async fn with_user(
    c: &mut SqliteConnection,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<Option<(SessionRow, UserRow)>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {SESSION_COLUMNS}, {USER_COLUMNS} FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.hash = ? AND s.expires_at > ?"
    ));
    let row = sqlx::query(sql)
        .bind(hash)
        .bind(ms(now))
        .fetch_optional(c)
        .await?;
    row.map(|r| Ok((session_from_row(&r)?, user_from_row(&r, 8)?)))
        .transpose()
}

async fn refresh(
    c: &mut SqliteConnection,
    hash: &str,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE sessions SET last_seen_at = ?, expires_at = ? WHERE hash = ? AND expires_at > ?",
    )
    .bind(ms(now))
    .bind(ms(expires_at))
    .bind(hash)
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(done.rows_affected() > 0)
}

async fn delete(c: &mut SqliteConnection, hash: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM sessions WHERE hash = ?")
        .bind(hash)
        .execute(c)
        .await?;
    Ok(done.rows_affected() > 0)
}

async fn delete_for_user(
    c: &mut SqliteConnection,
    user_id: &str,
    keep: Option<&str>,
) -> Result<u64> {
    let done = sqlx::query("DELETE FROM sessions WHERE user_id = ? AND hash IS NOT ?")
        .bind(user_id)
        .bind(keep)
        .execute(c)
        .await?;
    Ok(done.rows_affected())
}

async fn count_for_user(c: &mut SqliteConnection, user_id: &str) -> Result<u64> {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM sessions WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(c)
        .await?;
    Ok(n.max(0) as u64)
}

writes! {
    fn insert_session(session: &NewSession) -> () = insert;
    /// Slides a live session's expiry. False when it had already expired or was ended.
    fn refresh_session(hash: &str, now: DateTime<Utc>, expires_at: DateTime<Utc>) -> bool = refresh;
    fn delete_session(hash: &str) -> bool = delete;
    /// Ends every session of a user except `keep`. Returns how many ended.
    fn delete_user_sessions(user_id: &str, keep: Option<&str>) -> u64 = delete_for_user;
}

reads! {
    /// A session that has not expired at `now`, with its user (whatever the user's status: the
    /// caller decides what a disabled user may do).
    fn session_with_user(hash: &str, now: DateTime<Utc>) -> Option<(SessionRow, UserRow)> = with_user;
    fn count_user_sessions(user_id: &str) -> u64 = count_for_user;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::Role;

    fn session(hash: &str, user_id: &str) -> NewSession {
        NewSession {
            hash: hash.into(),
            user_id: user_id.into(),
            csrf: format!("csrf-{hash}"),
            created_at: t0(),
            expires_at: at(3600),
            ip: Some("127.0.0.1".into()),
            user_agent: Some("test".into()),
        }
    }

    #[tokio::test]
    async fn lifecycle() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        s.insert_session(&session("h1", &ada.id)).await.unwrap();

        let (row, u) = s.session_with_user("h1", at(10)).await.unwrap().unwrap();
        assert_eq!(u.id, ada.id);
        assert_eq!(row.csrf, "csrf-h1");
        assert_eq!(row.last_seen_at, t0());
        assert!(
            s.session_with_user("h1", at(3600)).await.unwrap().is_none(),
            "expired"
        );
        assert!(s.session_with_user("nope", at(1)).await.unwrap().is_none());

        assert!(s.refresh_session("h1", at(100), at(7200)).await.unwrap());
        let (row, _) = s.session_with_user("h1", at(5000)).await.unwrap().unwrap();
        assert_eq!(row.last_seen_at, at(100));
        assert_eq!(row.expires_at, at(7200));
        assert!(
            !s.refresh_session("h1", at(7200), at(9999)).await.unwrap(),
            "an expired session cannot be revived"
        );

        assert!(s.delete_session("h1").await.unwrap());
        assert!(!s.delete_session("h1").await.unwrap());
    }

    #[tokio::test]
    async fn ending_a_users_sessions_can_keep_one() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        let grace = user(&s, "grace", Role::Member).await;
        for h in ["a1", "a2", "a3"] {
            s.insert_session(&session(h, &ada.id)).await.unwrap();
        }
        s.insert_session(&session("g1", &grace.id)).await.unwrap();
        assert_eq!(
            s.delete_user_sessions(&ada.id, Some("a2")).await.unwrap(),
            2
        );
        assert_eq!(s.count_user_sessions(&ada.id).await.unwrap(), 1);
        assert!(s.session_with_user("a2", at(1)).await.unwrap().is_some());
        assert_eq!(s.delete_user_sessions(&ada.id, None).await.unwrap(), 1);
        assert_eq!(s.count_user_sessions(&grace.id).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn sessions_go_with_their_user() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        s.insert_session(&session("g1", &g.id)).await.unwrap();
        s.delete_user(&g.id).await.unwrap();
        assert!(s.session_with_user("g1", at(1)).await.unwrap().is_none());
        let e = s.insert_session(&session("g2", &g.id)).await.unwrap_err();
        assert!(matches!(e, crate::StoreError::Reference(_)), "{e}");
    }
}
