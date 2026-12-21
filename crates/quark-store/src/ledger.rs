//! The usage ledger: one interval per run of a pod, at the rate fixed when it was admitted.

use chrono::{DateTime, Utc};
use quark_model::Resources;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::pods::PodKind;
use crate::{Result, StoreError, dt, from_json, ms, opt_dt, to_json};

/// An interval to open.
#[derive(Clone, Debug, PartialEq)]
pub struct NewInterval {
    pub pod_uid: String,
    pub user_id: String,
    pub kind: PodKind,
    pub workload_id: String,
    pub node: String,
    pub resources: Resources,
    pub cu_rate: f64,
    pub started_at: DateTime<Utc>,
    /// Set when the run was first seen already over.
    pub ended_at: Option<DateTime<Utc>>,
    pub seen_at: DateTime<Utc>,
}

/// An interval as stored, with its owner's username (empty once the user is deleted).
#[derive(Clone, Debug, PartialEq)]
pub struct IntervalRow {
    pub id: i64,
    pub pod_uid: String,
    pub user_id: String,
    pub owner: String,
    pub kind: PodKind,
    pub workload_id: String,
    pub node: String,
    pub cu_rate: f64,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub last_seen_at: DateTime<Utc>,
}

const COLUMNS: &str = "i.id, i.pod_uid, i.user_id, coalesce(u.username, ''), i.kind, \
    i.workload_id, i.node, i.cu_rate, i.started_at, i.ended_at, i.last_seen_at";
const FROM: &str = "FROM usage_intervals i LEFT JOIN users u ON u.id = i.user_id";

fn from_row(r: &SqliteRow) -> Result<IntervalRow> {
    let kind: String = r.try_get(4)?;
    Ok(IntervalRow {
        id: r.try_get(0)?,
        pod_uid: r.try_get(1)?,
        user_id: r.try_get(2)?,
        owner: r.try_get(3)?,
        kind: match kind.as_str() {
            "job" => PodKind::Job,
            "service" => PodKind::Service,
            other => return Err(StoreError::Corrupt(format!("interval kind {other:?}"))),
        },
        workload_id: r.try_get(5)?,
        node: r.try_get(6)?,
        cu_rate: r.try_get(7)?,
        started_at: dt(r.try_get(8)?)?,
        ended_at: opt_dt(r.try_get(9)?)?,
        last_seen_at: dt(r.try_get(10)?)?,
    })
}

/// Opens an interval for a pod run unless one exists. True when it was opened.
async fn open(c: &mut SqliteConnection, i: &NewInterval) -> Result<bool> {
    Ok(sqlx::query(
        "INSERT INTO usage_intervals (pod_uid, user_id, kind, workload_id, node, resources, \
         cu_rate, started_at, ended_at, last_seen_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (pod_uid) DO NOTHING",
    )
    .bind(&i.pod_uid)
    .bind(&i.user_id)
    .bind(i.kind.as_str())
    .bind(&i.workload_id)
    .bind(&i.node)
    .bind(to_json(&i.resources))
    .bind(i.cu_rate)
    .bind(ms(i.started_at))
    .bind(i.ended_at.map(ms))
    .bind(ms(i.ended_at.unwrap_or(i.seen_at).max(i.started_at)))
    .execute(c)
    .await?
    .rows_affected()
        == 1)
}

/// Closes an open interval. A close earlier than its start closes it at its start.
async fn close(c: &mut SqliteConnection, pod_uid: &str, ended_at: DateTime<Utc>) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE usage_intervals SET ended_at = max(started_at, ?1), \
         last_seen_at = max(last_seen_at, max(started_at, ?1)) \
         WHERE pod_uid = ?2 AND ended_at IS NULL",
    )
    .bind(ms(ended_at))
    .bind(pod_uid)
    .execute(c)
    .await?
    .rows_affected()
        == 1)
}

/// Records that these open intervals' pods were seen running at `now`.
async fn heartbeat(
    c: &mut SqliteConnection,
    pod_uids: &[String],
    now: DateTime<Utc>,
) -> Result<()> {
    for uid in pod_uids {
        sqlx::query(
            "UPDATE usage_intervals SET last_seen_at = max(last_seen_at, ?) \
             WHERE pod_uid = ? AND ended_at IS NULL",
        )
        .bind(ms(now))
        .bind(uid)
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}

/// Closes an open interval at its last heartbeat: its pod went while nobody watched.
async fn close_at_last_seen(c: &mut SqliteConnection, pod_uid: &str) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE usage_intervals SET ended_at = last_seen_at WHERE pod_uid = ? AND ended_at IS NULL",
    )
    .bind(pod_uid)
    .execute(c)
    .await?
    .rows_affected()
        == 1)
}

async fn open_all(c: &mut SqliteConnection) -> Result<Vec<IntervalRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE i.ended_at IS NULL"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

/// Intervals that overlap `[from, to)`, open ones included.
async fn overlapping(
    c: &mut SqliteConnection,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<IntervalRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE i.started_at < ? AND (i.ended_at IS NULL OR i.ended_at > ?) \
         ORDER BY i.id"
    )))
    .bind(ms(to))
    .bind(ms(from))
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

async fn of_workload(c: &mut SqliteConnection, workload_id: &str) -> Result<Vec<IntervalRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE i.workload_id = ? ORDER BY i.id"
    )))
    .bind(workload_id)
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

/// The resources an interval's pod was admitted with.
pub fn interval_resources(raw: &str) -> Result<Resources> {
    from_json("interval resources", raw)
}

reads! {
    fn open_intervals() -> Vec<IntervalRow> = open_all;
    fn intervals_overlapping(from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<IntervalRow> = overlapping;
    fn workload_intervals(workload_id: &str) -> Vec<IntervalRow> = of_workload;
}

writes! {
    fn open_interval(interval: &NewInterval) -> bool = open;
    fn close_interval(pod_uid: &str, ended_at: DateTime<Utc>) -> bool = close;
    fn heartbeat_intervals(pod_uids: &[String], now: DateTime<Utc>) -> () = heartbeat;
    fn close_interval_at_last_seen(pod_uid: &str) -> bool = close_at_last_seen;
}
