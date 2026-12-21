//! Removing what has outlived its use: expired sessions, device codes, invites, idempotency keys
//! and old audit entries.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::sqlite::SqliteConnection;

use crate::macros::writes;
use crate::{Result, ms};

/// How long things are kept after they stop being useful.
#[derive(Clone, Copy, Debug)]
pub struct Retention {
    /// Idempotency keys, from when they were claimed.
    pub idempotency: Duration,
    /// Audit entries.
    pub audit: Duration,
    /// Device codes past their expiry, so a late poll still hears "expired" rather than nothing.
    pub device_codes: Duration,
    /// Invites past their expiry or acceptance, so a late click still hears why.
    pub invites: Duration,
}

impl Default for Retention {
    fn default() -> Self {
        Retention {
            idempotency: Duration::from_secs(24 * 3600),
            audit: Duration::from_secs(400 * 86_400),
            device_codes: Duration::from_secs(3600),
            invites: Duration::from_secs(30 * 86_400),
        }
    }
}

/// How many rows each step removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Housekeeping {
    pub sessions: u64,
    pub device_codes: u64,
    pub invites: u64,
    /// Changes of address whose link expired unopened.
    pub email_changes: u64,
    pub idempotency_keys: u64,
    pub audit_entries: u64,
}

impl Housekeeping {
    pub fn total(&self) -> u64 {
        self.sessions
            + self.device_codes
            + self.invites
            + self.email_changes
            + self.idempotency_keys
            + self.audit_entries
    }
}

fn before(now: DateTime<Utc>, d: Duration) -> i64 {
    ms(now).saturating_sub(i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

async fn run(c: &mut SqliteConnection, now: DateTime<Utc>, r: Retention) -> Result<Housekeeping> {
    let sessions = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(ms(now))
        .execute(&mut *c)
        .await?
        .rows_affected();
    let device_codes = sqlx::query("DELETE FROM device_codes WHERE expires_at <= ?")
        .bind(before(now, r.device_codes))
        .execute(&mut *c)
        .await?
        .rows_affected();
    let invites = sqlx::query(
        "DELETE FROM invites WHERE expires_at <= ?1 OR (accepted_at IS NOT NULL AND accepted_at <= ?1)",
    )
    .bind(before(now, r.invites))
    .execute(&mut *c)
    .await?
    .rows_affected();
    let email_changes = sqlx::query("DELETE FROM email_changes WHERE expires_at <= ?")
        .bind(ms(now))
        .execute(&mut *c)
        .await?
        .rows_affected();
    let idempotency_keys = sqlx::query("DELETE FROM idempotency_keys WHERE created_at <= ?")
        .bind(before(now, r.idempotency))
        .execute(&mut *c)
        .await?
        .rows_affected();
    let audit_entries = sqlx::query("DELETE FROM audit_log WHERE at <= ?")
        .bind(before(now, r.audit))
        .execute(&mut *c)
        .await?
        .rows_affected();
    Ok(Housekeeping {
        sessions,
        device_codes,
        invites,
        email_changes,
        idempotency_keys,
        audit_entries,
    })
}

writes! {
    /// Deletes everything that has outlived `retention` at `now`, in one transaction.
    fn housekeep(now: DateTime<Utc>, retention: Retention) -> Housekeeping = run;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use crate::{NewAuditEvent, NewDeviceCode, NewInvite, NewSession};
    use quark_model::{AuditOutcome, IdKind, Role, new_id};

    #[tokio::test]
    async fn removes_only_what_is_due() {
        let s = store().await;
        let g = user(&s, "grace", Role::Member).await;
        for (hash, expires) in [("old", 100), ("live", 10_000)] {
            s.insert_session(&NewSession {
                hash: hash.into(),
                user_id: g.id.clone(),
                csrf: "c".into(),
                created_at: t0(),
                expires_at: at(expires),
                ip: None,
                user_agent: None,
            })
            .await
            .unwrap();
        }
        for (hash, code, expires) in [("d-old", "AAAA", 100), ("d-recent", "BBBB", 4000)] {
            s.insert_device_code(&NewDeviceCode {
                hash: hash.into(),
                user_code: code.into(),
                client_name: "cli".into(),
                scopes: vec![],
                created_at: t0(),
                expires_at: at(expires),
            })
            .await
            .unwrap();
        }
        s.replace_invite(&NewInvite {
            id: new_id(IdKind::Invite),
            kind: quark_model::InviteKind::Reset,
            user_id: g.id.clone(),
            hash: "inv".into(),
            created_by: "ada".into(),
            created_at: t0(),
            expires_at: at(60),
        })
        .await
        .unwrap();
        s.claim_idempotency_key(
            &g.id,
            "k-old",
            "h",
            t0(),
            Duration::from_secs(1),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        s.claim_idempotency_key(
            &g.id,
            "k-new",
            "h",
            at(4000),
            Duration::from_secs(1),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        s.replace_email_change(&crate::NewEmailChange {
            user_id: g.id.clone(),
            hash: "ec".into(),
            new_email: "grace@new.example.com".into(),
            created_at: t0(),
            expires_at: at(100),
        })
        .await
        .unwrap();
        for secs in [0, 4000] {
            s.append_audit(&NewAuditEvent {
                at: at(secs),
                actor: "ada".into(),
                token: None,
                agent: None,
                action: "x".into(),
                target: None,
                outcome: AuditOutcome::Ok,
                summary: "x".into(),
                ip: None,
            })
            .await
            .unwrap();
        }

        let r = Retention {
            idempotency: Duration::from_secs(3600),
            audit: Duration::from_secs(3600),
            device_codes: Duration::from_secs(3600),
            invites: Duration::from_secs(3600),
        };
        let done = s.housekeep(at(4000), r).await.unwrap();
        assert_eq!(
            done,
            Housekeeping {
                sessions: 1,
                device_codes: 1,
                invites: 1,
                email_changes: 1,
                idempotency_keys: 1,
                audit_entries: 1,
            }
        );
        assert_eq!(done.total(), 6);
        assert!(
            s.session_with_user("live", at(4000))
                .await
                .unwrap()
                .is_some()
        );
        assert!(s.device_by_hash("d-recent").await.unwrap().is_some());
        assert_eq!(s.housekeep(at(4000), r).await.unwrap().total(), 0);
    }
}
