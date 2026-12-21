//! Services. Every change of state is guarded by the generation or the state it expects.

use chrono::{DateTime, Utc};
use quark_model::{ServiceSpec, ServiceState};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::{Result, StoreError, dt, from_json, ms, opt_dt, to_json};

/// What the owner wants of a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desired {
    Running,
    Stopped,
}

impl Desired {
    pub const fn as_str(self) -> &'static str {
        match self {
            Desired::Running => "running",
            Desired::Stopped => "stopped",
        }
    }
}

/// A service as stored, with its owner's username.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceRow {
    pub id: String,
    pub user_id: String,
    pub owner: String,
    pub spec: ServiceSpec,
    pub state: ServiceState,
    pub reason: String,
    pub message: String,
    pub desired: Desired,
    /// Goes up with every change that rolls the replicas.
    pub generation: u32,
    pub ready_replicas: u32,
    /// Units per hour of all replicas, fixed when the generation was admitted.
    pub cu_rate: f64,
    pub image: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub stopped_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    /// The version of the owner's profile picture, when they have one.
    pub owner_avatar: Option<String>,
}

/// A service to insert.
#[derive(Clone, Debug)]
pub struct NewService {
    pub id: String,
    pub user_id: String,
    pub spec: ServiceSpec,
    pub image: String,
    pub cu_rate: f64,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "s.id, s.user_id, u.username, s.spec, s.state, s.reason, s.message, \
    s.desired, s.generation, s.ready_replicas, s.cu_rate, s.image, s.created_at, s.updated_at, \
    s.started_at, s.stopped_at, s.expires_at, s.deleted_at, \
    (SELECT a.version FROM avatars a WHERE a.user_id = u.id)";
const FROM: &str = "FROM services s JOIN users u ON u.id = s.user_id";

fn from_row(r: &SqliteRow) -> Result<ServiceRow> {
    let spec: String = r.try_get(3)?;
    let state: String = r.try_get(4)?;
    let desired: String = r.try_get(7)?;
    Ok(ServiceRow {
        id: r.try_get(0)?,
        user_id: r.try_get(1)?,
        owner: r.try_get(2)?,
        spec: from_json("service spec", &spec)?,
        state: state
            .parse()
            .map_err(|e: String| StoreError::Corrupt(format!("service state: {e}")))?,
        reason: r.try_get(5)?,
        message: r.try_get(6)?,
        desired: match desired.as_str() {
            "stopped" => Desired::Stopped,
            _ => Desired::Running,
        },
        generation: r.try_get::<i64, _>(8)?.max(0) as u32,
        ready_replicas: r.try_get::<i64, _>(9)?.max(0) as u32,
        cu_rate: r.try_get(10)?,
        image: r.try_get(11)?,
        created_at: dt(r.try_get(12)?)?,
        updated_at: dt(r.try_get(13)?)?,
        started_at: opt_dt(r.try_get(14)?)?,
        stopped_at: opt_dt(r.try_get(15)?)?,
        expires_at: opt_dt(r.try_get(16)?)?,
        deleted_at: opt_dt(r.try_get(17)?)?,
        owner_avatar: r.try_get(18)?,
    })
}

async fn insert(c: &mut SqliteConnection, s: &NewService) -> Result<()> {
    sqlx::query(
        "INSERT INTO services (id, user_id, name, pipeline, spec, state, reason, message, desired, \
         generation, resources, cu_rate, image, created_at, updated_at, expires_at) \
         VALUES (?, ?, ?, ?, ?, 'deploying', 'pending', '', 'running', 1, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&s.id)
    .bind(&s.user_id)
    .bind(&s.spec.name)
    .bind(&s.spec.pipeline)
    .bind(to_json(&s.spec))
    .bind(to_json(&s.spec.total_resources()))
    .bind(s.cu_rate)
    .bind(&s.image)
    .bind(ms(s.created_at))
    .bind(ms(s.created_at))
    .bind(s.expires_at.map(ms))
    .execute(c)
    .await?;
    Ok(())
}

async fn by_id(c: &mut SqliteConnection, id: &str) -> Result<Option<ServiceRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE s.id = ?"
    )))
    .bind(id)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// A user's live (not deleted) service by name.
async fn by_name(
    c: &mut SqliteConnection,
    user_id: &str,
    name: &str,
) -> Result<Option<ServiceRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE s.user_id = ? AND s.name = ? AND s.deleted_at IS NULL"
    )))
    .bind(user_id)
    .bind(name)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// Services the controller looks after: every live one, and deleted ones that still have pods.
async fn tended(c: &mut SqliteConnection) -> Result<Vec<ServiceRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE s.deleted_at IS NULL \
         OR EXISTS (SELECT 1 FROM pods p WHERE p.workload_id = s.id) ORDER BY s.created_at, s.id"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

/// Which services to list.
#[derive(Clone, Debug, Default)]
pub struct ServiceFilter {
    pub user_id: Option<String>,
    pub states: Vec<ServiceState>,
    pub pipeline: Option<String>,
    /// Older than this `(created_at, id)`, for paging newest first.
    pub before: Option<(DateTime<Utc>, String)>,
    pub limit: u32,
}

async fn list(c: &mut SqliteConnection, f: &ServiceFilter) -> Result<Vec<ServiceRow>> {
    let mut sql = format!("SELECT {COLUMNS} {FROM} WHERE s.deleted_at IS NULL");
    if f.user_id.is_some() {
        sql.push_str(" AND s.user_id = ?");
    }
    if !f.states.is_empty() {
        sql.push_str(&format!(
            " AND s.state IN ({})",
            vec!["?"; f.states.len()].join(", ")
        ));
    }
    if f.pipeline.is_some() {
        sql.push_str(" AND s.pipeline = ?");
    }
    if f.before.is_some() {
        sql.push_str(" AND (s.created_at < ? OR (s.created_at = ? AND s.id < ?))");
    }
    sql.push_str(" ORDER BY s.created_at DESC, s.id DESC LIMIT ?");
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    if let Some(u) = &f.user_id {
        q = q.bind(u);
    }
    for s in &f.states {
        q = q.bind(s.as_str());
    }
    if let Some(p) = &f.pipeline {
        q = q.bind(p);
    }
    if let Some((t, id)) = &f.before {
        q = q.bind(ms(*t)).bind(ms(*t)).bind(id);
    }
    q = q.bind(i64::from(f.limit.max(1)));
    let rows = q.fetch_all(c).await?;
    rows.iter().map(from_row).collect()
}

async fn of_pipeline(
    c: &mut SqliteConnection,
    user_id: &str,
    pipeline: &str,
) -> Result<Vec<ServiceRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE s.user_id = ? AND s.pipeline = ? AND s.deleted_at IS NULL \
         ORDER BY s.created_at, s.id"
    )))
    .bind(user_id)
    .bind(pipeline)
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

async fn live_of(c: &mut SqliteConnection, user_id: &str) -> Result<Vec<ServiceRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE s.user_id = ? AND s.deleted_at IS NULL"
    )))
    .bind(user_id)
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

/// A service's new spec.
#[derive(Clone, Copy, Debug)]
pub struct SpecChange<'a> {
    pub spec: &'a ServiceSpec,
    /// The resolved image.
    pub image: &'a str,
    /// The rate its replicas are admitted at from now on.
    pub cu_rate: f64,
    /// Replace the replicas: a new generation.
    pub roll: bool,
    pub expires_at: Option<DateTime<Utc>>,
}

/// A new spec: rolls the replicas when `roll` is set (a new generation, admitted at `cu_rate`).
async fn update_spec(
    c: &mut SqliteConnection,
    id: &str,
    change: &SpecChange<'_>,
    now: DateTime<Utc>,
) -> Result<bool> {
    let SpecChange {
        spec,
        image,
        cu_rate,
        roll,
        expires_at,
    } = *change;
    let done = sqlx::query(
        "UPDATE services SET spec = ?, image = ?, cu_rate = ?, resources = ?, \
         generation = generation + ?, expires_at = ?, updated_at = ? \
         WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(to_json(spec))
    .bind(image)
    .bind(cu_rate)
    .bind(to_json(&spec.total_resources()))
    .bind(i64::from(roll))
    .bind(expires_at.map(ms))
    .bind(ms(now))
    .bind(id)
    .execute(c)
    .await?
    .rows_affected()
        == 1;
    Ok(done)
}

/// What the owner wants: running or stopped. Starting again clears an expiry that passed only for
/// a persistent service; a temporary one needs `extend` first.
async fn set_desired(
    c: &mut SqliteConnection,
    id: &str,
    desired: Desired,
    restart: bool,
    now: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        // Numbered parameters only: sqlx counts bare `?` on its own, so mixing the two styles
        // binds the wrong values.
        "UPDATE services SET desired = ?1, generation = generation + ?2, updated_at = ?3, \
         stopped_at = CASE WHEN ?1 = 'stopped' THEN ?3 ELSE stopped_at END \
         WHERE id = ?4 AND deleted_at IS NULL",
    )
    .bind(desired.as_str())
    .bind(i64::from(restart))
    .bind(ms(now))
    .bind(id)
    .execute(c)
    .await?
    .rows_affected()
        == 1;
    Ok(done)
}

/// What the controller saw: the state, why, and how many replicas are ready.
async fn set_state(
    c: &mut SqliteConnection,
    id: &str,
    state: ServiceState,
    reason: &str,
    message: &str,
    ready: u32,
    now: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        // Numbered parameters only: sqlx counts bare `?` on its own, so mixing the two styles
        // binds the wrong values.
        "UPDATE services SET state = ?1, reason = ?2, message = ?3, ready_replicas = ?4, \
         updated_at = CASE WHEN state = ?1 AND reason = ?2 AND message = ?3 AND ready_replicas = ?4 \
             THEN updated_at ELSE ?5 END, \
         started_at = CASE WHEN ?1 = 'running' AND started_at IS NULL THEN ?5 \
             WHEN ?1 IN ('stopped', 'suspended', 'expired') THEN NULL ELSE started_at END \
         WHERE id = ?6 AND deleted_at IS NULL \
         AND NOT (state = ?1 AND reason = ?2 AND message = ?3 AND ready_replicas = ?4)",
    )
    .bind(state.as_str())
    .bind(reason)
    .bind(message)
    .bind(i64::from(ready))
    .bind(ms(now))
    .bind(id)
    .execute(c)
    .await?
    .rows_affected()
        == 1;
    Ok(done)
}

/// Deletes a service: the record stays, marked deleted, until its pods are gone.
async fn mark_deleted(c: &mut SqliteConnection, id: &str, now: DateTime<Utc>) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE services SET deleted_at = ?, desired = 'stopped', updated_at = ? \
         WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(ms(now))
    .bind(ms(now))
    .bind(id)
    .execute(&mut *c)
    .await?
    .rows_affected()
        == 1;
    if done {
        crate::pods::end_workload(&mut *c, id, now).await?;
        sqlx::query("DELETE FROM routes WHERE target_id = ?")
            .bind(id)
            .execute(c)
            .await?;
    }
    Ok(done)
}

/// Live services per user, for the usage views.
async fn counts(c: &mut SqliteConnection) -> Result<Vec<(String, u32)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT user_id, count(*) FROM services WHERE deleted_at IS NULL \
         AND state IN ('deploying', 'running', 'degraded') GROUP BY user_id",
    )
    .fetch_all(c)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(u, n)| (u, n.max(0) as u32))
        .collect())
}

reads! {
    fn service_by_id(id: &str) -> Option<ServiceRow> = by_id;
    fn service_by_name(user_id: &str, name: &str) -> Option<ServiceRow> = by_name;
    fn tended_services() -> Vec<ServiceRow> = tended;
    fn list_services(filter: &ServiceFilter) -> Vec<ServiceRow> = list;
    fn pipeline_services(user_id: &str, pipeline: &str) -> Vec<ServiceRow> = of_pipeline;
    fn live_services_of(user_id: &str) -> Vec<ServiceRow> = live_of;
    fn service_counts() -> Vec<(String, u32)> = counts;
}

writes! {
    fn insert_service(service: &NewService) -> () = insert;
    fn update_service_spec(id: &str, change: &SpecChange<'_>, now: DateTime<Utc>) -> bool = update_spec;
    fn set_service_desired(id: &str, desired: Desired, restart: bool, now: DateTime<Utc>) -> bool = set_desired;
    fn set_service_state(id: &str, state: ServiceState, reason: &str, message: &str, ready: u32, now: DateTime<Utc>) -> bool = set_state;
    fn delete_service(id: &str, now: DateTime<Utc>) -> bool = mark_deleted;
}
