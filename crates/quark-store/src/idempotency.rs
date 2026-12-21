//! Idempotency keys: a request that creates something, sent again with the same key, gets the
//! first response instead of creating a second thing.
//!
//! A key is claimed before the request runs and completed with its response afterwards. The claim
//! is one statement on the single writer, so of two concurrent requests with the same key exactly
//! one is told [`Claim::Fresh`]; the other is told [`Claim::InFlight`] and waits for the first.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::sqlite::SqliteConnection;

use crate::macros::writes;
use crate::{Result, ms};

/// What claiming a key found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claim {
    /// The key is new (or its earlier claim was abandoned): run the request, then complete or
    /// release the key.
    Fresh,
    /// The same request already finished: answer with its response.
    Replay { status: u16, response: Vec<u8> },
    /// The same request is still running elsewhere. Wait and claim again.
    InFlight,
    /// The key was used with a different request. Refuse.
    Mismatch,
}

async fn claim(
    c: &mut SqliteConnection,
    user_id: &str,
    key: &str,
    request_hash: &str,
    now: DateTime<Utc>,
    keep_for: Duration,
    abandon_after: Duration,
) -> Result<Claim> {
    let keep_ms = i64::try_from(keep_for.as_millis()).unwrap_or(i64::MAX);
    let abandon_ms = i64::try_from(abandon_after.as_millis()).unwrap_or(i64::MAX);
    let now_ms = ms(now);

    let inserted = sqlx::query(
        "INSERT INTO idempotency_keys (user_id, key, request_hash, created_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT (user_id, key) DO NOTHING",
    )
    .bind(user_id)
    .bind(key)
    .bind(request_hash)
    .bind(now_ms)
    .execute(&mut *c)
    .await?;
    if inserted.rows_affected() == 1 {
        return Ok(Claim::Fresh);
    }

    let (hash, status, response, created_at): (String, Option<i64>, Option<Vec<u8>>, i64) =
        sqlx::query_as(
            "SELECT request_hash, status, response, created_at FROM idempotency_keys \
             WHERE user_id = ? AND key = ?",
        )
        .bind(user_id)
        .bind(key)
        .fetch_one(&mut *c)
        .await?;

    let age = now_ms.saturating_sub(created_at);
    let expired = age >= keep_ms;
    let abandoned = status.is_none() && age >= abandon_ms;
    if expired || abandoned {
        // Housekeeping has not removed it yet, or the server stopped while the first request
        // ran: start over with this request.
        sqlx::query(
            "UPDATE idempotency_keys SET request_hash = ?, status = NULL, response = NULL, \
             created_at = ? WHERE user_id = ? AND key = ?",
        )
        .bind(request_hash)
        .bind(now_ms)
        .bind(user_id)
        .bind(key)
        .execute(&mut *c)
        .await?;
        return Ok(Claim::Fresh);
    }
    if hash != request_hash {
        return Ok(Claim::Mismatch);
    }
    match (status, response) {
        (Some(status), Some(response)) => Ok(Claim::Replay {
            status: u16::try_from(status).unwrap_or(500),
            response,
        }),
        _ => Ok(Claim::InFlight),
    }
}

async fn complete(
    c: &mut SqliteConnection,
    user_id: &str,
    key: &str,
    status: u16,
    response: &[u8],
) -> Result<()> {
    sqlx::query(
        "UPDATE idempotency_keys SET status = ?, response = ? WHERE user_id = ? AND key = ?",
    )
    .bind(i64::from(status))
    .bind(response)
    .bind(user_id)
    .bind(key)
    .execute(c)
    .await?;
    Ok(())
}

async fn release(c: &mut SqliteConnection, user_id: &str, key: &str) -> Result<()> {
    sqlx::query("DELETE FROM idempotency_keys WHERE user_id = ? AND key = ? AND status IS NULL")
        .bind(user_id)
        .bind(key)
        .execute(c)
        .await?;
    Ok(())
}

writes! {
    /// Claims `key` for a request whose method, path and body hash to `request_hash`. Completed
    /// keys older than `keep_for` and unfinished claims older than `abandon_after` are taken over.
    fn claim_idempotency_key(
        user_id: &str,
        key: &str,
        request_hash: &str,
        now: DateTime<Utc>,
        keep_for: Duration,
        abandon_after: Duration,
    ) -> Claim = claim;
    /// Stores the response of a claimed key, for replays.
    fn complete_idempotency_key(user_id: &str, key: &str, status: u16, response: &[u8]) -> () = complete;
    /// Gives a claimed key up without a response (the request failed), so it can be used again.
    fn release_idempotency_key(user_id: &str, key: &str) -> () = release;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store};

    const DAY: Duration = Duration::from_secs(86_400);
    const MIN: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn claim_complete_replay() {
        let s = store().await;
        let c = s
            .claim_idempotency_key("u1", "k", "h", at(0), DAY, MIN)
            .await
            .unwrap();
        assert_eq!(c, Claim::Fresh);
        assert_eq!(
            s.claim_idempotency_key("u1", "k", "h", at(1), DAY, MIN)
                .await
                .unwrap(),
            Claim::InFlight
        );
        assert_eq!(
            s.claim_idempotency_key("u1", "k", "other", at(1), DAY, MIN)
                .await
                .unwrap(),
            Claim::Mismatch
        );
        assert_eq!(
            s.claim_idempotency_key("u2", "k", "h", at(1), DAY, MIN)
                .await
                .unwrap(),
            Claim::Fresh,
            "keys belong to a user"
        );
        s.complete_idempotency_key("u1", "k", 201, b"sealed")
            .await
            .unwrap();
        assert_eq!(
            s.claim_idempotency_key("u1", "k", "h", at(2), DAY, MIN)
                .await
                .unwrap(),
            Claim::Replay {
                status: 201,
                response: b"sealed".to_vec()
            }
        );
        assert_eq!(
            s.claim_idempotency_key("u1", "k", "h", at(86_400), DAY, MIN)
                .await
                .unwrap(),
            Claim::Fresh,
            "kept for a day"
        );
    }

    #[tokio::test]
    async fn released_and_abandoned_keys_can_be_used_again() {
        let s = store().await;
        s.claim_idempotency_key("u1", "k", "h", at(0), DAY, MIN)
            .await
            .unwrap();
        s.release_idempotency_key("u1", "k").await.unwrap();
        assert_eq!(
            s.claim_idempotency_key("u1", "k", "h2", at(1), DAY, MIN)
                .await
                .unwrap(),
            Claim::Fresh
        );
        assert_eq!(
            s.claim_idempotency_key("u1", "k", "h2", at(61), DAY, MIN)
                .await
                .unwrap(),
            Claim::Fresh,
            "abandoned after a minute in flight"
        );
    }

    #[tokio::test]
    async fn concurrent_claims_admit_one() {
        let s = store().await;
        let mut tasks = Vec::new();
        for _ in 0..16 {
            let s = s.clone();
            tasks.push(tokio::spawn(async move {
                s.claim_idempotency_key("u1", "k", "h", at(0), DAY, MIN)
                    .await
                    .unwrap()
            }));
        }
        let mut fresh = 0;
        for t in tasks {
            match t.await.unwrap() {
                Claim::Fresh => fresh += 1,
                Claim::InFlight => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(fresh, 1);
    }
}
