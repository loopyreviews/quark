//! API tokens. The secret is never stored, only its SHA-256.

use chrono::{DateTime, Utc};
use quark_model::{Scope, Token};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::users::{USER_COLUMNS, UserRow, user_from_row};
use crate::{Result, dt, from_json, ms, opt_dt, to_json};

#[derive(Clone)]
pub struct NewToken {
    pub id: String,
    pub user_id: String,
    pub name: String,
    /// SHA-256 of the secret, hex.
    pub hash: String,
    pub prefix: String,
    pub scopes: Vec<Scope>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TokenRow {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub prefix: String,
    pub scopes: Vec<Scope>,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
}

impl TokenRow {
    pub fn to_token(&self) -> Token {
        Token {
            id: self.id.clone(),
            name: self.name.clone(),
            prefix: self.prefix.clone(),
            scopes: self.scopes.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            last_used_at: self.last_used_at,
        }
    }

    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|e| e <= now)
    }
}

const TOKEN_COLUMNS: &str = "t.id, t.user_id, t.name, t.prefix, t.scopes, t.created_at, \
     t.expires_at, t.last_used_at";

fn token_from_row(r: &SqliteRow) -> Result<TokenRow> {
    let scopes: String = r.try_get(4)?;
    Ok(TokenRow {
        id: r.try_get(0)?,
        user_id: r.try_get(1)?,
        name: r.try_get(2)?,
        prefix: r.try_get(3)?,
        scopes: from_json("token scopes", &scopes)?,
        created_at: dt(r.try_get(5)?)?,
        expires_at: opt_dt(r.try_get(6)?)?,
        last_used_at: opt_dt(r.try_get(7)?)?,
    })
}

async fn insert(c: &mut SqliteConnection, t: &NewToken) -> Result<TokenRow> {
    sqlx::query(
        "INSERT INTO api_tokens (id, user_id, name, hash, prefix, scopes, created_at, expires_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&t.id)
    .bind(&t.user_id)
    .bind(&t.name)
    .bind(&t.hash)
    .bind(&t.prefix)
    .bind(to_json(&t.scopes))
    .bind(ms(t.created_at))
    .bind(t.expires_at.map(ms))
    .execute(&mut *c)
    .await?;
    by_id(c, &t.id)
        .await?
        .ok_or(crate::StoreError::NotFound("token"))
}

async fn by_id(c: &mut SqliteConnection, id: &str) -> Result<Option<TokenRow>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {TOKEN_COLUMNS} FROM api_tokens t WHERE t.id = ?"
    ));
    let row = sqlx::query(sql).bind(id).fetch_optional(c).await?;
    row.map(|r| token_from_row(&r)).transpose()
}

async fn with_user(c: &mut SqliteConnection, hash: &str) -> Result<Option<(TokenRow, UserRow)>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {TOKEN_COLUMNS}, {USER_COLUMNS} FROM api_tokens t JOIN users u ON u.id = t.user_id \
         WHERE t.hash = ?"
    ));
    let row = sqlx::query(sql).bind(hash).fetch_optional(c).await?;
    row.map(|r| Ok((token_from_row(&r)?, user_from_row(&r, 8)?)))
        .transpose()
}

/// Newest first; `before` is the `(created_at, id)` of the last token of the previous page.
async fn of_user(
    c: &mut SqliteConnection,
    user_id: &str,
    before: Option<(DateTime<Utc>, &str)>,
    limit: u32,
) -> Result<Vec<TokenRow>> {
    let (before_ms, before_id) = match before {
        Some((t, id)) => (ms(t), id),
        None => (i64::MAX, ""),
    };
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {TOKEN_COLUMNS} FROM api_tokens t WHERE t.user_id = ? \
         AND (t.created_at < ? OR (t.created_at = ? AND t.id < ?)) \
         ORDER BY t.created_at DESC, t.id DESC LIMIT ?"
    ));
    let rows = sqlx::query(sql)
        .bind(user_id)
        .bind(before_ms)
        .bind(before_ms)
        .bind(before_id)
        .bind(i64::from(limit))
        .fetch_all(c)
        .await?;
    rows.iter().map(token_from_row).collect()
}

async fn delete(c: &mut SqliteConnection, id: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM api_tokens WHERE id = ?")
        .bind(id)
        .execute(c)
        .await?;
    Ok(done.rows_affected() > 0)
}

async fn record_use(c: &mut SqliteConnection, uses: &[(String, DateTime<Utc>)]) -> Result<()> {
    for (id, at) in uses {
        sqlx::query(
            "UPDATE api_tokens SET last_used_at = ? WHERE id = ? \
             AND (last_used_at IS NULL OR last_used_at < ?)",
        )
        .bind(ms(*at))
        .bind(id)
        .bind(ms(*at))
        .execute(&mut *c)
        .await?;
        sqlx::query(
            "UPDATE users SET last_seen_at = ? WHERE id = (SELECT user_id FROM api_tokens WHERE id = ?) \
             AND (last_seen_at IS NULL OR last_seen_at < ?)",
        )
        .bind(ms(*at))
        .bind(id)
        .bind(ms(*at))
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}

writes! {
    /// Creates a token. A name the user already has is a conflict on `name`.
    fn insert_token(token: &NewToken) -> TokenRow = insert;
    fn delete_token(id: &str) -> bool = delete;
    /// Records when tokens were last used, in one transaction for a batch. Times only move forward,
    /// and the owners' `last_seen_at` moves with them. Tokens deleted since are skipped.
    fn record_token_use(uses: &[(String, DateTime<Utc>)]) -> () = record_use;
}

reads! {
    fn token_by_id(id: &str) -> Option<TokenRow> = by_id;
    /// The token whose secret hashes to `hash`, with its user, whether or not it has expired: the
    /// caller decides, so it can say why a token was refused.
    fn token_with_user(hash: &str) -> Option<(TokenRow, UserRow)> = with_user;
    /// A user's tokens, newest first.
    fn user_tokens(user_id: &str, before: Option<(DateTime<Utc>, &str)>, limit: u32) -> Vec<TokenRow> = of_user;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::{IdKind, Role, new_id};

    fn token(user_id: &str, name: &str, hash: &str, created: i64) -> NewToken {
        NewToken {
            id: new_id(IdKind::Token),
            user_id: user_id.into(),
            name: name.into(),
            hash: hash.into(),
            prefix: "qk_abcd".into(),
            scopes: vec![Scope::Read, Scope::Write],
            created_at: at(created),
            expires_at: None,
        }
    }

    #[tokio::test]
    async fn create_find_and_delete() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        let mut nt = token(&ada.id, "laptop", "h1", 0);
        nt.expires_at = Some(at(60));
        let t = s.insert_token(&nt).await.unwrap();
        assert_eq!(t.scopes, vec![Scope::Read, Scope::Write]);
        assert!(!t.is_expired(at(59)));
        assert!(t.is_expired(at(60)));
        assert_eq!(t.to_token().name, "laptop");

        let (found, u) = s.token_with_user("h1").await.unwrap().unwrap();
        assert_eq!(found, t);
        assert_eq!(u.username, "ada");
        assert!(s.token_with_user("h2").await.unwrap().is_none());
        assert_eq!(s.token_by_id(&t.id).await.unwrap().unwrap(), t);

        assert!(s.delete_token(&t.id).await.unwrap());
        assert!(!s.delete_token(&t.id).await.unwrap());
        assert!(s.token_with_user("h1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn names_are_unique_per_user() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        let grace = user(&s, "grace", Role::Member).await;
        s.insert_token(&token(&ada.id, "laptop", "h1", 0))
            .await
            .unwrap();
        let e = s
            .insert_token(&token(&ada.id, "laptop", "h2", 0))
            .await
            .unwrap_err();
        assert_eq!(e.conflict_field(), Some("name"));
        s.insert_token(&token(&grace.id, "laptop", "h3", 0))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn pages_newest_first() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        for i in 0..5 {
            s.insert_token(&token(&ada.id, &format!("t{i}"), &format!("h{i}"), i))
                .await
                .unwrap();
        }
        let first = s.user_tokens(&ada.id, None, 2).await.unwrap();
        assert_eq!(
            first.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["t4", "t3"]
        );
        let last = &first[1];
        let next = s
            .user_tokens(&ada.id, Some((last.created_at, &last.id)), 10)
            .await
            .unwrap();
        assert_eq!(
            next.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["t2", "t1", "t0"]
        );
    }

    #[tokio::test]
    async fn use_is_recorded_in_batches_and_never_goes_back() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        let t = s
            .insert_token(&token(&ada.id, "ci", "h1", 0))
            .await
            .unwrap();
        s.record_token_use(&[(t.id.clone(), at(30)), ("t-gone".into(), at(31))])
            .await
            .unwrap();
        s.record_token_use(&[(t.id.clone(), at(10))]).await.unwrap();
        let t2 = s.token_by_id(&t.id).await.unwrap().unwrap();
        assert_eq!(t2.last_used_at, Some(at(30)));
        let u = s.user_by_id(&ada.id).await.unwrap().unwrap();
        assert_eq!(u.last_seen_at, Some(at(30)));
        assert!(u.created_at <= t0());
    }
}
