//! Invites and password resets: single-use links. The link's token is never stored, only its
//! SHA-256.

use chrono::{DateTime, Utc};
use quark_model::{Invite, InviteKind};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::{Result, dt, ms, opt_dt};

#[derive(Clone)]
pub struct NewInvite {
    pub id: String,
    pub kind: InviteKind,
    pub user_id: String,
    /// SHA-256 of the link's token, hex.
    pub hash: String,
    /// The username of whoever created it.
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InviteRow {
    pub id: String,
    pub kind: InviteKind,
    pub user_id: String,
    /// The invited user's username.
    pub username: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub accepted_at: Option<DateTime<Utc>>,
}

impl InviteRow {
    /// The invite as the API returns it. `url` only in the response that created it.
    pub fn to_invite(&self, url: Option<String>) -> Invite {
        Invite {
            id: self.id.clone(),
            kind: self.kind,
            username: self.username.clone(),
            created_by: self.created_by.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            url,
            email: None,
        }
    }

    pub fn is_usable(&self, now: DateTime<Utc>) -> bool {
        self.accepted_at.is_none() && self.expires_at > now
    }
}

const INVITE_COLUMNS: &str = "i.id, i.user_id, u.username, i.created_by, i.created_at, \
     i.expires_at, i.accepted_at, i.kind";

pub(crate) fn kind_str(k: InviteKind) -> &'static str {
    match k {
        InviteKind::Invite => "invite",
        InviteKind::Reset => "reset",
    }
}

fn parse_kind(s: &str) -> Result<InviteKind> {
    match s {
        "invite" => Ok(InviteKind::Invite),
        "reset" => Ok(InviteKind::Reset),
        other => Err(crate::StoreError::Corrupt(format!("invite kind {other:?}"))),
    }
}

fn invite_from_row(r: &SqliteRow) -> Result<InviteRow> {
    let kind: String = r.try_get(7)?;
    Ok(InviteRow {
        id: r.try_get(0)?,
        kind: parse_kind(&kind)?,
        user_id: r.try_get(1)?,
        username: r.try_get(2)?,
        created_by: r.try_get(3)?,
        created_at: dt(r.try_get(4)?)?,
        expires_at: dt(r.try_get(5)?)?,
        accepted_at: opt_dt(r.try_get(6)?)?,
    })
}

async fn by_hash(c: &mut SqliteConnection, hash: &str) -> Result<Option<InviteRow>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {INVITE_COLUMNS} FROM invites i JOIN users u ON u.id = i.user_id WHERE i.hash = ?"
    ));
    let row = sqlx::query(sql).bind(hash).fetch_optional(c).await?;
    row.map(|r| invite_from_row(&r)).transpose()
}

async fn replace(c: &mut SqliteConnection, inv: &NewInvite) -> Result<InviteRow> {
    // A fresh link ends the earlier ones that were not used.
    sqlx::query("DELETE FROM invites WHERE user_id = ? AND accepted_at IS NULL")
        .bind(&inv.user_id)
        .execute(&mut *c)
        .await?;
    sqlx::query(
        "INSERT INTO invites (id, user_id, hash, created_by, created_at, expires_at, kind) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&inv.id)
    .bind(&inv.user_id)
    .bind(&inv.hash)
    .bind(&inv.created_by)
    .bind(ms(inv.created_at))
    .bind(ms(inv.expires_at))
    .bind(kind_str(inv.kind))
    .execute(&mut *c)
    .await?;
    by_hash(c, &inv.hash)
        .await?
        .ok_or(crate::StoreError::NotFound("invite"))
}

async fn accept(
    c: &mut SqliteConnection,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<Option<InviteRow>> {
    // The condition makes acceptance single-use even when two requests race: only one UPDATE can
    // see `accepted_at IS NULL`.
    let done = sqlx::query(
        "UPDATE invites SET accepted_at = ? WHERE hash = ? AND accepted_at IS NULL AND expires_at > ?",
    )
    .bind(ms(now))
    .bind(hash)
    .bind(ms(now))
    .execute(&mut *c)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    by_hash(c, hash).await
}

async fn end_for_user(c: &mut SqliteConnection, user_id: &str) -> Result<u64> {
    let done = sqlx::query("DELETE FROM invites WHERE user_id = ? AND accepted_at IS NULL")
        .bind(user_id)
        .execute(c)
        .await?;
    Ok(done.rows_affected())
}

writes! {
    /// Creates an invite and ends the user's earlier unused ones.
    fn replace_invite(invite: &NewInvite) -> InviteRow = replace;
    /// Marks an unused, unexpired invite accepted and returns it. `None` when it was already used,
    /// has expired or does not exist: look it up first to say which.
    fn accept_invite(hash: &str, now: DateTime<Utc>) -> Option<InviteRow> = accept;
    /// Ends a user's unused invites. Returns how many.
    fn end_user_invites(user_id: &str) -> u64 = end_for_user;
}

reads! {
    fn invite_by_hash(hash: &str) -> Option<InviteRow> = by_hash;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::{IdKind, Role, new_id};

    fn invite(user_id: &str, hash: &str) -> NewInvite {
        NewInvite {
            id: new_id(IdKind::Invite),
            kind: InviteKind::Invite,
            user_id: user_id.into(),
            hash: hash.into(),
            created_by: "ada".into(),
            created_at: t0(),
            expires_at: at(7 * 86_400),
        }
    }

    #[tokio::test]
    async fn accept_once() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        let inv = s.replace_invite(&invite(&g.id, "h1")).await.unwrap();
        assert_eq!(inv.username, "grace");
        assert_eq!(inv.kind, InviteKind::Invite);
        assert!(inv.is_usable(at(1)));
        assert_eq!(inv.to_invite(None).url, None);

        let ok = s.accept_invite("h1", at(10)).await.unwrap().unwrap();
        assert_eq!(ok.accepted_at, Some(at(10)));
        assert!(
            s.accept_invite("h1", at(11)).await.unwrap().is_none(),
            "single use"
        );
        assert!(
            !s.invite_by_hash("h1")
                .await
                .unwrap()
                .unwrap()
                .is_usable(at(12))
        );
        assert!(s.accept_invite("missing", at(11)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn resets_keep_their_kind() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        let mut r = invite(&g.id, "h1");
        r.kind = InviteKind::Reset;
        assert_eq!(s.replace_invite(&r).await.unwrap().kind, InviteKind::Reset);
        assert_eq!(
            s.invite_by_hash("h1")
                .await
                .unwrap()
                .unwrap()
                .to_invite(None)
                .kind,
            InviteKind::Reset
        );
    }

    #[tokio::test]
    async fn expired_invites_are_refused() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        s.replace_invite(&invite(&g.id, "h1")).await.unwrap();
        assert!(
            s.accept_invite("h1", at(7 * 86_400))
                .await
                .unwrap()
                .is_none(),
            "expired at the instant it ends"
        );
    }

    #[tokio::test]
    async fn a_fresh_invite_ends_earlier_ones() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        s.replace_invite(&invite(&g.id, "h1")).await.unwrap();
        s.replace_invite(&invite(&g.id, "h2")).await.unwrap();
        assert!(s.invite_by_hash("h1").await.unwrap().is_none());
        assert!(s.invite_by_hash("h2").await.unwrap().is_some());
        assert_eq!(s.end_user_invites(&g.id).await.unwrap(), 1);
        assert!(s.invite_by_hash("h2").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn concurrent_accepts_admit_one() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        s.replace_invite(&invite(&g.id, "h1")).await.unwrap();
        let mut tasks = Vec::new();
        for i in 0..10 {
            let s = s.clone();
            tasks.push(tokio::spawn(async move {
                s.accept_invite("h1", at(i)).await.unwrap().is_some()
            }));
        }
        let mut accepted = 0;
        for t in tasks {
            accepted += usize::from(t.await.unwrap());
        }
        assert_eq!(accepted, 1);
    }
}
