//! Device codes: signing a command-line client in from a browser. The device code is never
//! stored, only its SHA-256; the token is minted when the client polls after approval.

use chrono::{DateTime, Utc};
use quark_model::Scope;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::{Result, StoreError, dt, from_json, ms, opt_dt, to_json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceStatus {
    /// Nobody has answered yet.
    Pending,
    /// Approved; the client has not collected its token yet.
    Approved,
    Denied,
    /// Approved and the token was handed out. Further polls learn nothing.
    Used,
}

impl DeviceStatus {
    fn as_str(self) -> &'static str {
        match self {
            DeviceStatus::Pending => "pending",
            DeviceStatus::Approved => "approved",
            DeviceStatus::Denied => "denied",
            DeviceStatus::Used => "used",
        }
    }

    fn parse(s: &str) -> Result<DeviceStatus> {
        Ok(match s {
            "pending" => DeviceStatus::Pending,
            "approved" => DeviceStatus::Approved,
            "denied" => DeviceStatus::Denied,
            "used" => DeviceStatus::Used,
            other => return Err(StoreError::Corrupt(format!("device status {other:?}"))),
        })
    }
}

#[derive(Clone)]
pub struct NewDeviceCode {
    /// SHA-256 of the device code, hex.
    pub hash: String,
    /// The short code a person confirms, normalised (upper case, no separator).
    pub user_code: String,
    pub client_name: String,
    pub scopes: Vec<Scope>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRow {
    pub hash: String,
    pub user_code: String,
    pub client_name: String,
    pub scopes: Vec<Scope>,
    pub status: DeviceStatus,
    /// Who approved or denied it.
    pub user_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub polled_at: Option<DateTime<Utc>>,
}

impl DeviceRow {
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at <= now
    }
}

const DEVICE_COLUMNS: &str = "hash, user_code, client_name, scopes, status, user_id, created_at, \
     expires_at, decided_at, polled_at";

fn device_from_row(r: &SqliteRow) -> Result<DeviceRow> {
    let scopes: String = r.try_get(3)?;
    let status: String = r.try_get(4)?;
    Ok(DeviceRow {
        hash: r.try_get(0)?,
        user_code: r.try_get(1)?,
        client_name: r.try_get(2)?,
        scopes: from_json("device scopes", &scopes)?,
        status: DeviceStatus::parse(&status)?,
        user_id: r.try_get(5)?,
        created_at: dt(r.try_get(6)?)?,
        expires_at: dt(r.try_get(7)?)?,
        decided_at: opt_dt(r.try_get(8)?)?,
        polled_at: opt_dt(r.try_get(9)?)?,
    })
}

async fn insert(c: &mut SqliteConnection, d: &NewDeviceCode) -> Result<()> {
    sqlx::query(
        "INSERT INTO device_codes (hash, user_code, client_name, scopes, created_at, expires_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&d.hash)
    .bind(&d.user_code)
    .bind(&d.client_name)
    .bind(to_json(&d.scopes))
    .bind(ms(d.created_at))
    .bind(ms(d.expires_at))
    .execute(c)
    .await?;
    Ok(())
}

async fn by_user_code(c: &mut SqliteConnection, code: &str) -> Result<Option<DeviceRow>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {DEVICE_COLUMNS} FROM device_codes WHERE user_code = ?"
    ));
    let row = sqlx::query(sql).bind(code).fetch_optional(c).await?;
    row.map(|r| device_from_row(&r)).transpose()
}

async fn by_hash(c: &mut SqliteConnection, hash: &str) -> Result<Option<DeviceRow>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "SELECT {DEVICE_COLUMNS} FROM device_codes WHERE hash = ?"
    ));
    let row = sqlx::query(sql).bind(hash).fetch_optional(c).await?;
    row.map(|r| device_from_row(&r)).transpose()
}

async fn decide(
    c: &mut SqliteConnection,
    user_code: &str,
    user_id: &str,
    approve: bool,
    now: DateTime<Utc>,
) -> Result<Option<DeviceRow>> {
    let status = if approve {
        DeviceStatus::Approved
    } else {
        DeviceStatus::Denied
    };
    let done = sqlx::query(
        "UPDATE device_codes SET status = ?, user_id = ?, decided_at = ? \
         WHERE user_code = ? AND status = 'pending' AND expires_at > ?",
    )
    .bind(status.as_str())
    .bind(user_id)
    .bind(ms(now))
    .bind(user_code)
    .bind(ms(now))
    .execute(&mut *c)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    by_user_code(c, user_code).await
}

async fn mark_polled(c: &mut SqliteConnection, hash: &str, now: DateTime<Utc>) -> Result<()> {
    sqlx::query("UPDATE device_codes SET polled_at = ? WHERE hash = ?")
        .bind(ms(now))
        .bind(hash)
        .execute(c)
        .await?;
    Ok(())
}

async fn mark_used(c: &mut SqliteConnection, hash: &str) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE device_codes SET status = 'used' WHERE hash = ? AND status = 'approved'",
    )
    .bind(hash)
    .execute(c)
    .await?;
    Ok(done.rows_affected() > 0)
}

writes! {
    /// Stores a new device code. A clashing user code is a conflict on `user_code`: draw another.
    fn insert_device_code(code: &NewDeviceCode) -> () = insert;
    /// Approves or denies a pending, unexpired request. `None` when it is not pending any more,
    /// has expired or does not exist.
    fn decide_device_code(user_code: &str, user_id: &str, approve: bool, now: DateTime<Utc>) -> Option<DeviceRow> = decide;
    /// Records a poll, so the next one can be refused if it comes too soon.
    fn mark_device_polled(hash: &str, now: DateTime<Utc>) -> () = mark_polled;
    /// Moves an approved request to used. False when it was not approved (or already used): only
    /// one poll can collect the token. Call it in the transaction that creates the token.
    fn mark_device_used(hash: &str) -> bool = mark_used;
}

reads! {
    fn device_by_user_code(user_code: &str) -> Option<DeviceRow> = by_user_code;
    fn device_by_hash(hash: &str) -> Option<DeviceRow> = by_hash;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::Role;

    fn code(hash: &str, user_code: &str) -> NewDeviceCode {
        NewDeviceCode {
            hash: hash.into(),
            user_code: user_code.into(),
            client_name: "laptop".into(),
            scopes: vec![Scope::Read, Scope::Write],
            created_at: t0(),
            expires_at: at(600),
        }
    }

    #[tokio::test]
    async fn approve_then_collect_once() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        s.insert_device_code(&code("h1", "BCDFGHJK")).await.unwrap();
        let d = s.device_by_user_code("BCDFGHJK").await.unwrap().unwrap();
        assert_eq!(d.status, DeviceStatus::Pending);
        assert_eq!(d.scopes, vec![Scope::Read, Scope::Write]);

        let d = s
            .decide_device_code("BCDFGHJK", &ada.id, true, at(10))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(d.status, DeviceStatus::Approved);
        assert_eq!(d.user_id.as_deref(), Some(ada.id.as_str()));
        assert!(
            s.decide_device_code("BCDFGHJK", &ada.id, false, at(11))
                .await
                .unwrap()
                .is_none(),
            "a decision is final"
        );

        s.mark_device_polled("h1", at(12)).await.unwrap();
        assert_eq!(
            s.device_by_hash("h1").await.unwrap().unwrap().polled_at,
            Some(at(12))
        );
        assert!(s.mark_device_used("h1").await.unwrap());
        assert!(!s.mark_device_used("h1").await.unwrap(), "only once");
        assert_eq!(
            s.device_by_hash("h1").await.unwrap().unwrap().status,
            DeviceStatus::Used
        );
    }

    #[tokio::test]
    async fn denied_and_expired() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Admin).await;
        s.insert_device_code(&code("h1", "AAAA")).await.unwrap();
        s.insert_device_code(&code("h2", "BBBB")).await.unwrap();
        let d = s
            .decide_device_code("AAAA", &ada.id, false, at(1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(d.status, DeviceStatus::Denied);
        assert!(!s.mark_device_used("h1").await.unwrap());

        assert!(
            s.decide_device_code("BBBB", &ada.id, true, at(600))
                .await
                .unwrap()
                .is_none(),
            "expired"
        );
        assert!(
            s.device_by_hash("h2")
                .await
                .unwrap()
                .unwrap()
                .is_expired(at(600))
        );
    }

    #[tokio::test]
    async fn user_codes_are_unique() {
        let s = store().await;
        s.insert_device_code(&code("h1", "AAAA")).await.unwrap();
        let e = s.insert_device_code(&code("h2", "AAAA")).await.unwrap_err();
        assert_eq!(e.conflict_field(), Some("user_code"));
    }
}
