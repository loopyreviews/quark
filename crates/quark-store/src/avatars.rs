//! Profile pictures: one per user at most, removed with the user by cascade.
//!
//! The store keeps bytes as it is given them. What a picture may be (its kind, read from its first
//! bytes, and its size) is the caller's to check.

use chrono::{DateTime, Utc};
use sqlx::Row;
use sqlx::sqlite::SqliteConnection;

use crate::macros::{reads, writes};
use crate::{Result, dt, ms};

/// A stored picture.
#[derive(Clone, PartialEq, Eq)]
pub struct AvatarRow {
    pub user_id: String,
    /// Changes with the bytes; part of the picture's URL.
    pub version: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for AvatarRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AvatarRow")
            .field("user_id", &self.user_id)
            .field("version", &self.version)
            .field("content_type", &self.content_type)
            .field("bytes", &self.bytes.len())
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

async fn set(
    c: &mut SqliteConnection,
    user_id: &str,
    version: &str,
    content_type: &str,
    bytes: &[u8],
    now: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO avatars (user_id, version, content_type, bytes, updated_at) \
         VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT(user_id) DO UPDATE SET version = excluded.version, \
         content_type = excluded.content_type, bytes = excluded.bytes, \
         updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(version)
    .bind(content_type)
    .bind(bytes)
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(())
}

async fn delete(c: &mut SqliteConnection, user_id: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM avatars WHERE user_id = ?")
        .bind(user_id)
        .execute(c)
        .await?;
    Ok(done.rows_affected() > 0)
}

async fn get(c: &mut SqliteConnection, user_id: &str) -> Result<Option<AvatarRow>> {
    let row = sqlx::query(
        "SELECT user_id, version, content_type, bytes, updated_at FROM avatars WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_optional(c)
    .await?;
    row.map(|r| {
        Ok(AvatarRow {
            user_id: r.try_get(0)?,
            version: r.try_get(1)?,
            content_type: r.try_get(2)?,
            bytes: r.try_get(3)?,
            updated_at: dt(r.try_get(4)?)?,
        })
    })
    .transpose()
}

async fn versions(c: &mut SqliteConnection) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT u.username, a.version FROM avatars a JOIN users u ON u.id = a.user_id \
         ORDER BY u.username",
    )
    .fetch_all(c)
    .await?)
}

writes! {
    /// Sets a user's picture, replacing the one they had.
    fn set_avatar(user_id: &str, version: &str, content_type: &str, bytes: &[u8], now: DateTime<Utc>) -> () = set;
    /// Removes a user's picture. False when they had none.
    fn delete_avatar(user_id: &str) -> bool = delete;
}

reads! {
    fn avatar_of(user_id: &str) -> Option<AvatarRow> = get;
    /// `(username, version)` of everyone with a picture, for drawing people named by username.
    fn avatar_versions() -> Vec<(String, String)> = versions;
}

#[cfg(test)]
mod tests {
    use crate::testing::{at, store};
    use crate::users::tests::user;
    use quark_model::Role;

    #[tokio::test]
    async fn set_replace_read_and_remove() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        assert!(s.avatar_of(&ada.id).await.unwrap().is_none());
        assert_eq!(ada.avatar, None);
        assert_eq!(ada.to_ref().avatar_url, None);

        s.set_avatar(&ada.id, "v1", "image/png", b"\x89PNG one", at(1))
            .await
            .unwrap();
        let got = s.avatar_of(&ada.id).await.unwrap().unwrap();
        assert_eq!(
            (got.version.as_str(), got.content_type.as_str()),
            ("v1", "image/png")
        );
        assert_eq!(got.bytes, b"\x89PNG one");
        assert_eq!(got.updated_at, at(1));
        assert!(
            !format!("{got:?}").contains("PNG"),
            "debug leaves out the bytes"
        );

        s.set_avatar(&ada.id, "v2", "image/webp", b"RIFF two", at(2))
            .await
            .unwrap();
        let got = s.avatar_of(&ada.id).await.unwrap().unwrap();
        assert_eq!(
            (got.version.as_str(), got.bytes.as_slice()),
            ("v2", &b"RIFF two"[..])
        );

        // Every read of the user carries the version, and the URL built from it.
        let row = s.user_by_username("ada").await.unwrap().unwrap();
        assert_eq!(row.avatar.as_deref(), Some("v2"));
        assert_eq!(
            row.to_ref().avatar_url.as_deref(),
            Some("/api/v1/users/ada/avatar?v=v2")
        );
        assert_eq!(
            s.avatar_versions().await.unwrap(),
            [("ada".to_string(), "v2".to_string())]
        );

        assert!(s.delete_avatar(&ada.id).await.unwrap());
        assert!(!s.delete_avatar(&ada.id).await.unwrap());
        assert!(s.avatar_of(&ada.id).await.unwrap().is_none());
        assert_eq!(s.user_by_id(&ada.id).await.unwrap().unwrap().avatar, None);
    }

    #[tokio::test]
    async fn a_picture_goes_with_its_user() {
        let s = store().await;
        let grace = user(&s, "grace", Role::Member).await;
        s.set_avatar(&grace.id, "v1", "image/jpeg", &[0xFF, 0xD8, 0xFF], at(1))
            .await
            .unwrap();
        assert!(s.delete_user(&grace.id).await.unwrap());
        assert!(s.avatar_of(&grace.id).await.unwrap().is_none());
        let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM avatars")
            .fetch_one(&mut *s.reader().await.unwrap())
            .await
            .unwrap();
        assert_eq!(n, 0);
        assert!(s.avatar_versions().await.unwrap().is_empty());
    }
}
