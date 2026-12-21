//! The platform settings document and the server's own key-value state.

use chrono::{DateTime, Utc};
use quark_model::Settings;
use sqlx::sqlite::SqliteConnection;

use crate::macros::{reads, writes};
use crate::{Result, dt, from_json, ms, to_json};

/// The `settings` key that holds [`Settings`].
const PLATFORM: &str = "platform";

async fn get_settings(c: &mut SqliteConnection) -> Result<Option<(Settings, DateTime<Utc>)>> {
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT value, updated_at FROM settings WHERE key = ?")
            .bind(PLATFORM)
            .fetch_optional(c)
            .await?;
    row.map(|(v, at)| Ok((from_json("settings", &v)?, dt(at)?)))
        .transpose()
}

async fn put_settings(c: &mut SqliteConnection, s: &Settings, now: DateTime<Utc>) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(PLATFORM)
    .bind(to_json(s))
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(())
}

async fn get(c: &mut SqliteConnection, key: &str) -> Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM kv WHERE key = ?")
        .bind(key)
        .fetch_optional(c)
        .await?;
    Ok(row.map(|(v,)| v))
}

async fn put(c: &mut SqliteConnection, key: &str, value: &str, now: DateTime<Utc>) -> Result<()> {
    sqlx::query(
        "INSERT INTO kv (key, value, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(())
}

async fn put_if_absent(
    c: &mut SqliteConnection,
    key: &str,
    value: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        "INSERT INTO kv (key, value, updated_at) VALUES (?, ?, ?) ON CONFLICT (key) DO NOTHING",
    )
    .bind(key)
    .bind(value)
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(done.rows_affected() > 0)
}

async fn delete(c: &mut SqliteConnection, key: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM kv WHERE key = ?")
        .bind(key)
        .execute(c)
        .await?;
    Ok(done.rows_affected() > 0)
}

writes! {
    /// Replaces the settings document.
    fn put_settings(settings: &Settings, now: DateTime<Utc>) -> () = put_settings;
    fn kv_put(key: &str, value: &str, now: DateTime<Utc>) -> () = put;
    /// Stores `value` unless the key exists. True when it was stored.
    fn kv_put_if_absent(key: &str, value: &str, now: DateTime<Utc>) -> bool = put_if_absent;
    fn kv_delete(key: &str) -> bool = delete;
}

reads! {
    /// The stored settings and when they last changed. `None` before an admin ever saved them:
    /// the caller uses the defaults.
    fn stored_settings() -> Option<(Settings, DateTime<Utc>)> = get_settings;
    fn kv_get(key: &str) -> Option<String> = get;
}

impl crate::Store {
    /// The settings, or the defaults when none were saved.
    pub async fn settings(&self) -> Result<Settings> {
        Ok(self
            .stored_settings()
            .await?
            .map(|(s, _)| s)
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::{at, store, t0};

    #[tokio::test]
    async fn settings_default_until_saved() {
        let s = store().await;
        assert!(s.stored_settings().await.unwrap().is_none());
        assert_eq!(
            s.settings().await.unwrap(),
            quark_model::Settings::default()
        );
        let mut new = quark_model::Settings::default();
        new.queue.preemption = true;
        s.put_settings(&new, at(5)).await.unwrap();
        let (got, when) = s.stored_settings().await.unwrap().unwrap();
        assert_eq!(got, new);
        assert_eq!(when, at(5));
        new.queue.backfill = false;
        s.put_settings(&new, at(6)).await.unwrap();
        assert_eq!(s.settings().await.unwrap(), new);
    }

    #[tokio::test]
    async fn unreadable_settings_are_reported() {
        let s = store().await;
        let mut tx = s.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) VALUES ('platform', '{\"nope\":1}', 0)",
        )
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert!(matches!(
            s.settings().await,
            Err(crate::StoreError::Corrupt(_))
        ));
    }

    #[tokio::test]
    async fn kv() {
        let s = store().await;
        assert_eq!(s.kv_get("a").await.unwrap(), None);
        assert!(s.kv_put_if_absent("a", "1", t0()).await.unwrap());
        assert!(!s.kv_put_if_absent("a", "2", t0()).await.unwrap());
        assert_eq!(s.kv_get("a").await.unwrap().as_deref(), Some("1"));
        s.kv_put("a", "3", t0()).await.unwrap();
        assert_eq!(s.kv_get("a").await.unwrap().as_deref(), Some("3"));
        assert!(s.kv_delete("a").await.unwrap());
        assert!(!s.kv_delete("a").await.unwrap());
    }
}
