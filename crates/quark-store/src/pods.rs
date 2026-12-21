//! Admitted pods: what holds room on which node, at which rate, for the scheduler and the ledger.

use chrono::{DateTime, Utc};
use quark_model::{Priority, Resources};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::{Result, StoreError, dt, from_json, ms, opt_dt, to_json};

/// What a pod belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PodKind {
    Job,
    Service,
}

impl PodKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            PodKind::Job => "job",
            PodKind::Service => "service",
        }
    }

    fn parse(s: &str) -> Result<PodKind> {
        match s {
            "job" => Ok(PodKind::Job),
            "service" => Ok(PodKind::Service),
            other => Err(StoreError::Corrupt(format!("pod kind {other:?}"))),
        }
    }
}

/// A pod to admit.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPod {
    pub name: String,
    pub workload_id: String,
    pub kind: PodKind,
    pub user_id: String,
    pub namespace: String,
    pub generation: u32,
    pub index: u32,
    pub node: String,
    pub resources: Resources,
    pub cu_rate: f64,
    pub priority: Priority,
    pub preemptible: bool,
    pub admitted_at: DateTime<Utc>,
    pub deadline_at: Option<DateTime<Utc>>,
}

/// An admitted pod, with what the controllers have learnt about it.
#[derive(Clone, Debug, PartialEq)]
pub struct PodRow {
    pub name: String,
    pub workload_id: String,
    pub kind: PodKind,
    pub user_id: String,
    /// The owner's username.
    pub owner: String,
    pub namespace: String,
    pub generation: u32,
    pub index: u32,
    pub node: String,
    pub resources: Resources,
    pub cu_rate: f64,
    pub priority: Priority,
    pub preemptible: bool,
    pub admitted_at: DateTime<Utc>,
    pub deadline_at: Option<DateTime<Utc>>,
    /// The cluster's id, once the pod was seen.
    pub uid: Option<String>,
    pub ready: bool,
    pub waiting_since: Option<DateTime<Utc>>,
    /// No longer wanted: the row goes once the cluster has let the pod go.
    pub ended_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "p.name, p.workload_id, p.kind, p.user_id, coalesce(u.username, ''), \
    p.namespace, p.generation, p.idx, p.node, p.resources, p.cu_rate, p.priority, p.preemptible, \
    p.admitted_at, p.deadline_at, p.uid, p.ready, p.waiting_since, p.ended_at";
const FROM: &str = "FROM pods p LEFT JOIN users u ON u.id = p.user_id";

fn from_row(r: &SqliteRow) -> Result<PodRow> {
    let kind: String = r.try_get(2)?;
    let resources: String = r.try_get(9)?;
    Ok(PodRow {
        name: r.try_get(0)?,
        workload_id: r.try_get(1)?,
        kind: PodKind::parse(&kind)?,
        user_id: r.try_get(3)?,
        owner: r.try_get(4)?,
        namespace: r.try_get(5)?,
        generation: r.try_get::<i64, _>(6)?.max(0) as u32,
        index: r.try_get::<i64, _>(7)?.max(0) as u32,
        node: r.try_get(8)?,
        resources: from_json("pod resources", &resources)?,
        cu_rate: r.try_get(10)?,
        priority: Priority::from_rank(r.try_get::<i64, _>(11)? as i32),
        preemptible: r.try_get(12)?,
        admitted_at: dt(r.try_get(13)?)?,
        deadline_at: opt_dt(r.try_get(14)?)?,
        uid: r.try_get(15)?,
        ready: r.try_get(16)?,
        waiting_since: opt_dt(r.try_get(17)?)?,
        ended_at: opt_dt(r.try_get(18)?)?,
    })
}

pub(crate) async fn insert(c: &mut SqliteConnection, pods: &[NewPod]) -> Result<()> {
    for p in pods {
        sqlx::query(
            "INSERT INTO pods (name, workload_id, kind, user_id, namespace, generation, idx, node, \
             resources, cu_rate, priority, preemptible, admitted_at, deadline_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&p.name)
        .bind(&p.workload_id)
        .bind(p.kind.as_str())
        .bind(&p.user_id)
        .bind(&p.namespace)
        .bind(i64::from(p.generation))
        .bind(i64::from(p.index))
        .bind(&p.node)
        .bind(to_json(&p.resources))
        .bind(p.cu_rate)
        .bind(p.priority.rank())
        .bind(p.preemptible)
        .bind(ms(p.admitted_at))
        .bind(p.deadline_at.map(ms))
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}

/// Ends every wanted pod of a workload.
pub(crate) async fn end_workload(
    c: &mut SqliteConnection,
    workload_id: &str,
    now: DateTime<Utc>,
) -> Result<u64> {
    Ok(
        sqlx::query("UPDATE pods SET ended_at = ? WHERE workload_id = ? AND ended_at IS NULL")
            .bind(ms(now))
            .bind(workload_id)
            .execute(c)
            .await?
            .rows_affected(),
    )
}

async fn all(c: &mut SqliteConnection) -> Result<Vec<PodRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} ORDER BY p.workload_id, p.generation, p.idx"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

async fn of(c: &mut SqliteConnection, workload_id: &str) -> Result<Vec<PodRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE p.workload_id = ? ORDER BY p.generation, p.idx"
    )))
    .bind(workload_id)
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

async fn by_name(c: &mut SqliteConnection, name: &str) -> Result<Option<PodRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE p.name = ?"
    )))
    .bind(name)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// Records the cluster's id for a pod and whether it is ready.
async fn observe(c: &mut SqliteConnection, name: &str, uid: &str, ready: bool) -> Result<()> {
    sqlx::query("UPDATE pods SET uid = ?, ready = ? WHERE name = ?")
        .bind(uid)
        .bind(ready)
        .bind(name)
        .execute(c)
        .await?;
    Ok(())
}

/// Records when a pod was first seen unable to pull its image, or clears it.
async fn waiting(c: &mut SqliteConnection, name: &str, since: Option<DateTime<Utc>>) -> Result<()> {
    sqlx::query(
        "UPDATE pods SET waiting_since = CASE WHEN ?1 IS NULL THEN NULL ELSE coalesce(waiting_since, ?1) END \
         WHERE name = ?2",
    )
    .bind(since.map(ms))
    .bind(name)
    .execute(c)
    .await?;
    Ok(())
}

/// Ends one pod.
async fn end(c: &mut SqliteConnection, name: &str, now: DateTime<Utc>) -> Result<bool> {
    Ok(
        sqlx::query("UPDATE pods SET ended_at = ? WHERE name = ? AND ended_at IS NULL")
            .bind(ms(now))
            .bind(name)
            .execute(c)
            .await?
            .rows_affected()
            == 1,
    )
}

/// Forgets an ended pod once the cluster no longer has it.
async fn forget(c: &mut SqliteConnection, name: &str) -> Result<()> {
    sqlx::query("DELETE FROM pods WHERE name = ? AND ended_at IS NOT NULL")
        .bind(name)
        .execute(c)
        .await?;
    Ok(())
}

/// Moves the deadline of a workload's wanted pods, for a service whose lifetime changed.
async fn set_deadline(
    c: &mut SqliteConnection,
    workload_id: &str,
    deadline: Option<DateTime<Utc>>,
) -> Result<()> {
    sqlx::query("UPDATE pods SET deadline_at = ? WHERE workload_id = ? AND ended_at IS NULL")
        .bind(deadline.map(ms))
        .bind(workload_id)
        .execute(c)
        .await?;
    Ok(())
}

reads! {
    fn all_pods() -> Vec<PodRow> = all;
    fn pods_of(workload_id: &str) -> Vec<PodRow> = of;
    fn pod_by_name(name: &str) -> Option<PodRow> = by_name;
}

writes! {
    fn insert_pods(pods: &[NewPod]) -> () = insert;
    fn end_workload_pods(workload_id: &str, now: DateTime<Utc>) -> u64 = end_workload;
    fn observe_pod(name: &str, uid: &str, ready: bool) -> () = observe;
    fn pod_waiting(name: &str, since: Option<DateTime<Utc>>) -> () = waiting;
    fn end_pod(name: &str, now: DateTime<Utc>) -> bool = end;
    fn forget_pod(name: &str) -> () = forget;
    fn set_pods_deadline(workload_id: &str, deadline: Option<DateTime<Utc>>) -> () = set_deadline;
}
