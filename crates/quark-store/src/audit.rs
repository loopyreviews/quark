//! The audit log: who did what to what, and how it went.

use chrono::{DateTime, Utc};
use quark_model::{AuditEvent, AuditOutcome};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::{Result, StoreError, dt, ms};

/// An entry to append. Never put a secret or a request body in it.
#[derive(Clone, Debug)]
pub struct NewAuditEvent {
    pub at: DateTime<Utc>,
    pub actor: String,
    pub token: Option<String>,
    pub agent: Option<String>,
    pub action: String,
    pub target: Option<String>,
    pub outcome: AuditOutcome,
    pub summary: String,
    pub ip: Option<String>,
}

/// Which entries to list. Every field narrows; `before` pages backwards by id.
#[derive(Clone, Debug, Default)]
pub struct AuditFilter {
    pub actor: Option<String>,
    pub action: Option<String>,
    pub target: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    /// Only entries with a smaller id: the last id of the previous page.
    pub before: Option<i64>,
    pub limit: u32,
}

fn outcome_str(o: AuditOutcome) -> &'static str {
    match o {
        AuditOutcome::Ok => "ok",
        AuditOutcome::Denied => "denied",
        AuditOutcome::Error => "error",
    }
}

fn parse_outcome(s: &str) -> Result<AuditOutcome> {
    Ok(match s {
        "ok" => AuditOutcome::Ok,
        "denied" => AuditOutcome::Denied,
        "error" => AuditOutcome::Error,
        other => return Err(StoreError::Corrupt(format!("audit outcome {other:?}"))),
    })
}

fn event_from_row(r: &SqliteRow) -> Result<AuditEvent> {
    let outcome: String = r.try_get(7)?;
    let actor: String = r.try_get(2)?;
    let avatar: Option<String> = r.try_get(10)?;
    Ok(AuditEvent {
        id: r.try_get(0)?,
        at: dt(r.try_get(1)?)?,
        actor_avatar_url: avatar.map(|v| quark_model::avatar_url(&actor, &v)),
        actor,
        token: r.try_get(3)?,
        agent: r.try_get(4)?,
        action: r.try_get(5)?,
        target: r.try_get(6)?,
        outcome: parse_outcome(&outcome)?,
        summary: r.try_get(8)?,
        ip: r.try_get(9)?,
    })
}

async fn append(c: &mut SqliteConnection, e: &NewAuditEvent) -> Result<i64> {
    let done = sqlx::query(
        "INSERT INTO audit_log (at, actor, token, agent, action, target, outcome, summary, ip) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(ms(e.at))
    .bind(&e.actor)
    .bind(&e.token)
    .bind(&e.agent)
    .bind(&e.action)
    .bind(&e.target)
    .bind(outcome_str(e.outcome))
    .bind(&e.summary)
    .bind(&e.ip)
    .execute(c)
    .await?;
    Ok(done.last_insert_rowid())
}

async fn list(c: &mut SqliteConnection, f: &AuditFilter) -> Result<Vec<AuditEvent>> {
    // One fixed statement whose optional filters switch off when their value is NULL: no SQL is
    // assembled from input, and SQLite still uses the indexes for the filters that are set.
    let rows = sqlx::query(
        "SELECT l.id, l.at, l.actor, l.token, l.agent, l.action, l.target, l.outcome, l.summary, \
         l.ip, (SELECT a.version FROM avatars a JOIN users u ON u.id = a.user_id \
                WHERE u.username = l.actor) \
         FROM audit_log l \
         WHERE (?1 IS NULL OR actor = ?1) \
           AND (?2 IS NULL OR action = ?2) \
           AND (?3 IS NULL OR target = ?3) \
           AND (?4 IS NULL OR at >= ?4) \
           AND (?5 IS NULL OR at < ?5) \
           AND (?6 IS NULL OR id < ?6) \
         ORDER BY id DESC LIMIT ?7",
    )
    .bind(&f.actor)
    .bind(&f.action)
    .bind(&f.target)
    .bind(f.since.map(ms))
    .bind(f.until.map(ms))
    .bind(f.before)
    .bind(i64::from(f.limit))
    .fetch_all(c)
    .await?;
    rows.iter().map(event_from_row).collect()
}

writes! {
    /// Appends an entry and returns its id.
    fn append_audit(event: &NewAuditEvent) -> i64 = append;
}

reads! {
    /// Entries matching the filter, newest first.
    fn list_audit(filter: &AuditFilter) -> Vec<AuditEvent> = list;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store};

    fn event(secs: i64, actor: &str, action: &str, target: &str) -> NewAuditEvent {
        NewAuditEvent {
            at: at(secs),
            actor: actor.into(),
            token: None,
            agent: Some("claude".into()),
            action: action.into(),
            target: Some(target.into()),
            outcome: AuditOutcome::Ok,
            summary: format!("{actor} did {action}"),
            ip: Some("127.0.0.1".into()),
        }
    }

    #[tokio::test]
    async fn append_and_filter() {
        let s = store().await;
        let mut ids = Vec::new();
        ids.push(
            s.append_audit(&event(1, "ada", "user.create", "grace"))
                .await
                .unwrap(),
        );
        ids.push(
            s.append_audit(&event(2, "ada", "settings.update", "settings"))
                .await
                .unwrap(),
        );
        let mut denied = event(3, "grace", "user.update", "ada");
        denied.outcome = AuditOutcome::Denied;
        denied.token = Some("ci".into());
        ids.push(s.append_audit(&denied).await.unwrap());
        assert!(ids.windows(2).all(|w| w[0] < w[1]));

        let all = s
            .list_audit(&AuditFilter {
                limit: 10,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].actor, "grace", "newest first");
        assert_eq!(all[0].outcome, AuditOutcome::Denied);
        assert_eq!(all[0].token.as_deref(), Some("ci"));

        let by_actor = s
            .list_audit(&AuditFilter {
                actor: Some("ada".into()),
                limit: 10,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(by_actor.len(), 2);

        let by_action_target = s
            .list_audit(&AuditFilter {
                action: Some("user.create".into()),
                target: Some("grace".into()),
                limit: 10,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(by_action_target.len(), 1);

        let window = s
            .list_audit(&AuditFilter {
                since: Some(at(2)),
                until: Some(at(3)),
                limit: 10,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(window.len(), 1);
        assert_eq!(window[0].action, "settings.update");

        let page = s
            .list_audit(&AuditFilter {
                before: Some(ids[2]),
                limit: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, ids[1]);
    }
}
