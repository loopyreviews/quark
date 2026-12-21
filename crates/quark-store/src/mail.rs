//! Email: the settings an admin saved, and changes of address waiting for their link.
//!
//! The settings' secret is sealed by the server before it gets here. A change's link token is
//! never stored, only its SHA-256.

use chrono::{DateTime, Utc};
use sqlx::Row;
use sqlx::sqlite::SqliteConnection;

use crate::macros::{reads, writes};
use crate::{Result, dt, ms};

/// The email settings saved from the dashboard.
#[derive(Clone, PartialEq, Eq)]
pub struct MailSettingsRow {
    /// `ses` or `smtp`.
    pub provider: String,
    /// The non-secret fields, as JSON.
    pub config: String,
    /// The secret, sealed with the master key.
    pub sealed: Vec<u8>,
    pub updated_by: String,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for MailSettingsRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MailSettingsRow")
            .field("provider", &self.provider)
            .field("config", &self.config)
            .field("updated_by", &self.updated_by)
            .finish_non_exhaustive()
    }
}

async fn get_settings(c: &mut SqliteConnection) -> Result<Option<MailSettingsRow>> {
    let row = sqlx::query(
        "SELECT provider, config, secret_enc, updated_by, updated_at FROM mail_settings WHERE id = 1",
    )
    .fetch_optional(c)
    .await?;
    row.map(|r| {
        Ok(MailSettingsRow {
            provider: r.try_get(0)?,
            config: r.try_get(1)?,
            sealed: r.try_get(2)?,
            updated_by: r.try_get(3)?,
            updated_at: dt(r.try_get(4)?)?,
        })
    })
    .transpose()
}

async fn put_settings(c: &mut SqliteConnection, row: &MailSettingsRow) -> Result<()> {
    sqlx::query(
        "INSERT INTO mail_settings (id, provider, config, secret_enc, updated_by, updated_at) \
         VALUES (1, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET provider = excluded.provider, \
         config = excluded.config, secret_enc = excluded.secret_enc, \
         updated_by = excluded.updated_by, updated_at = excluded.updated_at",
    )
    .bind(&row.provider)
    .bind(&row.config)
    .bind(&row.sealed)
    .bind(&row.updated_by)
    .bind(ms(row.updated_at))
    .execute(c)
    .await?;
    Ok(())
}

async fn delete_settings(c: &mut SqliteConnection) -> Result<bool> {
    Ok(sqlx::query("DELETE FROM mail_settings")
        .execute(c)
        .await?
        .rows_affected()
        > 0)
}

/// A change of address to create.
#[derive(Clone, Debug)]
pub struct NewEmailChange {
    pub user_id: String,
    /// SHA-256 of the link's token, hex.
    pub hash: String,
    pub new_email: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// A change of address waiting for its link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmailChangeRow {
    pub user_id: String,
    pub new_email: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

fn change_from_row(r: &sqlx::sqlite::SqliteRow) -> Result<EmailChangeRow> {
    Ok(EmailChangeRow {
        user_id: r.try_get(0)?,
        new_email: r.try_get(1)?,
        created_at: dt(r.try_get(2)?)?,
        expires_at: dt(r.try_get(3)?)?,
    })
}

async fn replace_change(c: &mut SqliteConnection, ch: &NewEmailChange) -> Result<()> {
    // One per account: a new request replaces the last.
    sqlx::query(
        "INSERT INTO email_changes (user_id, hash, new_email, created_at, expires_at) \
         VALUES (?, ?, ?, ?, ?) ON CONFLICT (user_id) DO UPDATE SET hash = excluded.hash, \
         new_email = excluded.new_email, created_at = excluded.created_at, \
         expires_at = excluded.expires_at",
    )
    .bind(&ch.user_id)
    .bind(&ch.hash)
    .bind(&ch.new_email)
    .bind(ms(ch.created_at))
    .bind(ms(ch.expires_at))
    .execute(c)
    .await?;
    Ok(())
}

async fn change_of_user(
    c: &mut SqliteConnection,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<EmailChangeRow>> {
    let row = sqlx::query(
        "SELECT user_id, new_email, created_at, expires_at FROM email_changes \
         WHERE user_id = ? AND expires_at > ?",
    )
    .bind(user_id)
    .bind(ms(now))
    .fetch_optional(c)
    .await?;
    row.as_ref().map(change_from_row).transpose()
}

async fn take_change(
    c: &mut SqliteConnection,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<Option<EmailChangeRow>> {
    // Delete and read in one statement, so a link works once even when two requests race.
    let row = sqlx::query(
        "DELETE FROM email_changes WHERE hash = ? \
         RETURNING user_id, new_email, created_at, expires_at",
    )
    .bind(hash)
    .fetch_optional(c)
    .await?;
    Ok(row
        .as_ref()
        .map(change_from_row)
        .transpose()?
        .filter(|r| r.expires_at > now))
}

async fn cancel_change(c: &mut SqliteConnection, user_id: &str) -> Result<bool> {
    Ok(sqlx::query("DELETE FROM email_changes WHERE user_id = ?")
        .bind(user_id)
        .execute(c)
        .await?
        .rows_affected()
        > 0)
}

reads! {
    /// The email settings an admin saved, if any.
    fn mail_settings() -> Option<MailSettingsRow> = get_settings;
    /// A user's change of address that has not expired.
    fn email_change_of_user(user_id: &str, now: DateTime<Utc>) -> Option<EmailChangeRow> = change_of_user;
}

writes! {
    fn put_mail_settings(row: &MailSettingsRow) -> () = put_settings;
    /// Removes the saved settings. False when there were none.
    fn delete_mail_settings() -> bool = delete_settings;
    /// Records a change of address, replacing the user's earlier one.
    fn replace_email_change(change: &NewEmailChange) -> () = replace_change;
    /// Uses a change's link: removes the change and returns it, `None` when there is no such
    /// change or it has expired.
    fn take_email_change(hash: &str, now: DateTime<Utc>) -> Option<EmailChangeRow> = take_change;
    /// Drops a user's pending change. False when there was none.
    fn cancel_email_change(user_id: &str) -> bool = cancel_change;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::Role;

    #[tokio::test]
    async fn settings_round_trip_and_hide_their_secret() {
        let s = store().await;
        assert!(s.mail_settings().await.unwrap().is_none());
        let row = MailSettingsRow {
            provider: "ses".into(),
            config: r#"{"from":"Quark <noreply@example.com>"}"#.into(),
            sealed: vec![1, 2, 3],
            updated_by: "ada".into(),
            updated_at: t0(),
        };
        s.put_mail_settings(&row).await.unwrap();
        assert_eq!(s.mail_settings().await.unwrap().unwrap(), row);
        assert!(!format!("{row:?}").contains("sealed"));
        let mut again = row.clone();
        again.provider = "smtp".into();
        again.sealed = vec![9];
        s.put_mail_settings(&again).await.unwrap();
        assert_eq!(s.mail_settings().await.unwrap().unwrap(), again);
        assert!(s.delete_mail_settings().await.unwrap());
        assert!(!s.delete_mail_settings().await.unwrap());
        assert!(s.mail_settings().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_change_is_one_per_account_used_once_and_expires() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        let change = |hash: &str, email: &str, expires: i64| NewEmailChange {
            user_id: g.id.clone(),
            hash: hash.into(),
            new_email: email.into(),
            created_at: t0(),
            expires_at: at(expires),
        };
        s.replace_email_change(&change("h1", "a@example.com", 1800))
            .await
            .unwrap();
        s.replace_email_change(&change("h2", "b@example.com", 1800))
            .await
            .unwrap();
        assert_eq!(
            s.email_change_of_user(&g.id, at(1))
                .await
                .unwrap()
                .unwrap()
                .new_email,
            "b@example.com"
        );
        assert!(
            s.take_email_change("h1", at(1)).await.unwrap().is_none(),
            "replaced"
        );
        let used = s.take_email_change("h2", at(1)).await.unwrap().unwrap();
        assert_eq!(used.new_email, "b@example.com");
        assert!(
            s.take_email_change("h2", at(2)).await.unwrap().is_none(),
            "used once"
        );

        s.replace_email_change(&change("h3", "c@example.com", 1800))
            .await
            .unwrap();
        assert!(
            s.email_change_of_user(&g.id, at(1800))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            s.take_email_change("h3", at(1800)).await.unwrap().is_none(),
            "expired"
        );

        s.replace_email_change(&change("h4", "d@example.com", 1800))
            .await
            .unwrap();
        assert!(s.cancel_email_change(&g.id).await.unwrap());
        assert!(!s.cancel_email_change(&g.id).await.unwrap());
        assert!(s.take_email_change("h4", at(1)).await.unwrap().is_none());
    }
}
