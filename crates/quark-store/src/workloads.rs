//! What workloads use and leave behind: their timeline, secrets, volumes and gateway routes.

use chrono::{DateTime, Utc};
use quark_model::{Memory, WorkloadEvent};
use sqlx::Row;
use sqlx::sqlite::SqliteConnection;

use crate::macros::{reads, writes};
use crate::{Result, dt, ms, opt_dt};

// Events ------------------------------------------------------------------------------------------

/// How many events a workload keeps; older ones are dropped as new ones arrive.
const EVENTS_KEPT: i64 = 500;

async fn add_event(
    c: &mut SqliteConnection,
    workload_id: &str,
    at: DateTime<Utc>,
    kind: &str,
    message: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO workload_events (workload_id, at, kind, message) VALUES (?, ?, ?, ?)")
        .bind(workload_id)
        .bind(ms(at))
        .bind(kind)
        .bind(message)
        .execute(&mut *c)
        .await?;
    sqlx::query(
        "DELETE FROM workload_events WHERE workload_id = ?1 AND id <= \
         (SELECT id FROM workload_events WHERE workload_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
    )
    .bind(workload_id)
    .bind(EVENTS_KEPT)
    .execute(c)
    .await?;
    Ok(())
}

async fn events(c: &mut SqliteConnection, workload_id: &str) -> Result<Vec<WorkloadEvent>> {
    let rows = sqlx::query(
        "SELECT at, kind, message FROM workload_events WHERE workload_id = ? ORDER BY id",
    )
    .bind(workload_id)
    .fetch_all(c)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(WorkloadEvent {
                at: dt(r.try_get(0)?)?,
                kind: r.try_get(1)?,
                message: r.try_get(2)?,
            })
        })
        .collect()
}

// Secrets -----------------------------------------------------------------------------------------

/// A secret's metadata. The sealed value never leaves the store except through `secret_value`.
#[derive(Clone, Debug, PartialEq)]
pub struct SecretRow {
    pub user_id: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

async fn put_secret(
    c: &mut SqliteConnection,
    user_id: &str,
    name: &str,
    sealed: &[u8],
    now: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO secrets (user_id, name, value_enc, created_at, updated_at) VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT (user_id, name) DO UPDATE SET value_enc = excluded.value_enc, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(name)
    .bind(sealed)
    .bind(ms(now))
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(())
}

async fn secrets_of(c: &mut SqliteConnection, user_id: &str) -> Result<Vec<SecretRow>> {
    let rows = sqlx::query(
        "SELECT user_id, name, created_at, updated_at FROM secrets WHERE user_id = ? ORDER BY name",
    )
    .bind(user_id)
    .fetch_all(c)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(SecretRow {
                user_id: r.try_get(0)?,
                name: r.try_get(1)?,
                created_at: dt(r.try_get(2)?)?,
                updated_at: dt(r.try_get(3)?)?,
            })
        })
        .collect()
}

async fn secret_value(
    c: &mut SqliteConnection,
    user_id: &str,
    name: &str,
) -> Result<Option<Vec<u8>>> {
    let row: Option<(Vec<u8>,)> =
        sqlx::query_as("SELECT value_enc FROM secrets WHERE user_id = ? AND name = ?")
            .bind(user_id)
            .bind(name)
            .fetch_optional(c)
            .await?;
    Ok(row.map(|(v,)| v))
}

async fn delete_secret(c: &mut SqliteConnection, user_id: &str, name: &str) -> Result<bool> {
    Ok(
        sqlx::query("DELETE FROM secrets WHERE user_id = ? AND name = ?")
            .bind(user_id)
            .bind(name)
            .execute(c)
            .await?
            .rows_affected()
            == 1,
    )
}

// Volumes -----------------------------------------------------------------------------------------

/// A volume as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct VolumeRow {
    pub id: String,
    pub user_id: String,
    pub owner: String,
    pub name: String,
    pub size: Memory,
    /// Where its data lives, once bound.
    pub node: Option<String>,
    pub created_at: DateTime<Utc>,
}

const VOLUME_COLUMNS: &str =
    "v.id, v.user_id, u.username, v.name, v.size_mib, v.node, v.created_at";

fn volume_from_row(r: &sqlx::sqlite::SqliteRow) -> Result<VolumeRow> {
    Ok(VolumeRow {
        id: r.try_get(0)?,
        user_id: r.try_get(1)?,
        owner: r.try_get(2)?,
        name: r.try_get(3)?,
        size: Memory::from_mib(r.try_get::<i64, _>(4)?.max(0) as u64),
        node: r.try_get(5)?,
        created_at: dt(r.try_get(6)?)?,
    })
}

/// Creates a volume unless the user has one of that name. True when it was created.
async fn create_volume(
    c: &mut SqliteConnection,
    id: &str,
    user_id: &str,
    name: &str,
    size: Memory,
    now: DateTime<Utc>,
) -> Result<bool> {
    Ok(sqlx::query(
        "INSERT INTO volumes (id, user_id, name, size_mib, created_at) VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT (user_id, name) DO NOTHING",
    )
    .bind(id)
    .bind(user_id)
    .bind(name)
    .bind(size.mib() as i64)
    .bind(ms(now))
    .execute(c)
    .await?
    .rows_affected()
        == 1)
}

async fn volumes_of(c: &mut SqliteConnection, user_id: Option<&str>) -> Result<Vec<VolumeRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {VOLUME_COLUMNS} FROM volumes v JOIN users u ON u.id = v.user_id \
         WHERE ?1 IS NULL OR v.user_id = ?1 ORDER BY u.username, v.name"
    )))
    .bind(user_id)
    .fetch_all(c)
    .await?;
    rows.iter().map(volume_from_row).collect()
}

async fn volume(c: &mut SqliteConnection, user_id: &str, name: &str) -> Result<Option<VolumeRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {VOLUME_COLUMNS} FROM volumes v JOIN users u ON u.id = v.user_id \
         WHERE v.user_id = ? AND v.name = ?"
    )))
    .bind(user_id)
    .bind(name)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(volume_from_row).transpose()
}

async fn bind_volume(
    c: &mut SqliteConnection,
    user_id: &str,
    name: &str,
    node: &str,
) -> Result<()> {
    sqlx::query("UPDATE volumes SET node = ? WHERE user_id = ? AND name = ? AND node IS NULL")
        .bind(node)
        .bind(user_id)
        .bind(name)
        .execute(c)
        .await?;
    Ok(())
}

async fn delete_volume(c: &mut SqliteConnection, user_id: &str, name: &str) -> Result<bool> {
    Ok(
        sqlx::query("DELETE FROM volumes WHERE user_id = ? AND name = ?")
            .bind(user_id)
            .bind(name)
            .execute(c)
            .await?
            .rows_affected()
            == 1,
    )
}

// Routes ------------------------------------------------------------------------------------------

/// A hostname the gateway answers.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteRow {
    pub hostname: String,
    /// `service` or `control`.
    pub kind: String,
    pub target_id: String,
    pub user_id: String,
    pub public: bool,
    pub integration_id: Option<String>,
    pub dns_record_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

const ROUTE_COLUMNS: &str =
    "hostname, kind, target_id, user_id, public, integration_id, dns_record_id, created_at";

fn route_from_row(r: &sqlx::sqlite::SqliteRow) -> Result<RouteRow> {
    Ok(RouteRow {
        hostname: r.try_get(0)?,
        kind: r.try_get(1)?,
        target_id: r.try_get(2)?,
        user_id: r.try_get(3)?,
        public: r.try_get(4)?,
        integration_id: r.try_get(5)?,
        dns_record_id: r.try_get(6)?,
        created_at: dt(r.try_get(7)?)?,
    })
}

/// Claims a hostname. A hostname another target holds is a conflict naming `hostname`.
async fn insert_route(c: &mut SqliteConnection, r: &RouteRow) -> Result<()> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO routes ({ROUTE_COLUMNS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?)"
    )))
    .bind(r.hostname.to_ascii_lowercase())
    .bind(&r.kind)
    .bind(&r.target_id)
    .bind(&r.user_id)
    .bind(r.public)
    .bind(&r.integration_id)
    .bind(&r.dns_record_id)
    .bind(ms(r.created_at))
    .execute(c)
    .await?;
    Ok(())
}

async fn routes_of(c: &mut SqliteConnection, target_id: &str) -> Result<Vec<RouteRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} FROM routes WHERE target_id = ? ORDER BY public, hostname"
    )))
    .bind(target_id)
    .fetch_all(c)
    .await?;
    rows.iter().map(route_from_row).collect()
}

async fn all_routes(c: &mut SqliteConnection) -> Result<Vec<RouteRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} FROM routes ORDER BY hostname"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(route_from_row).collect()
}

async fn route(c: &mut SqliteConnection, hostname: &str) -> Result<Option<RouteRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROUTE_COLUMNS} FROM routes WHERE hostname = ?"
    )))
    .bind(hostname.to_ascii_lowercase())
    .fetch_optional(c)
    .await?;
    row.as_ref().map(route_from_row).transpose()
}

async fn delete_routes(c: &mut SqliteConnection, target_id: &str) -> Result<u64> {
    Ok(sqlx::query("DELETE FROM routes WHERE target_id = ?")
        .bind(target_id)
        .execute(c)
        .await?
        .rows_affected())
}

/// When a finished pod's log was archived, kept with the events so a restart does not redo it.
async fn last_event_at(
    c: &mut SqliteConnection,
    workload_id: &str,
    kind: &str,
) -> Result<Option<DateTime<Utc>>> {
    let row: Option<(Option<i64>,)> =
        sqlx::query_as("SELECT max(at) FROM workload_events WHERE workload_id = ? AND kind = ?")
            .bind(workload_id)
            .bind(kind)
            .fetch_optional(c)
            .await?;
    opt_dt(row.and_then(|(v,)| v))
}

reads! {
    fn workload_events(workload_id: &str) -> Vec<WorkloadEvent> = events;
    fn last_event_at(workload_id: &str, kind: &str) -> Option<DateTime<Utc>> = last_event_at;
    fn secrets_of(user_id: &str) -> Vec<SecretRow> = secrets_of;
    fn sealed_secret(user_id: &str, name: &str) -> Option<Vec<u8>> = secret_value;
    fn volumes(user_id: Option<&str>) -> Vec<VolumeRow> = volumes_of;
    fn volume(user_id: &str, name: &str) -> Option<VolumeRow> = volume;
    fn routes_of(target_id: &str) -> Vec<RouteRow> = routes_of;
    fn routes() -> Vec<RouteRow> = all_routes;
    fn route(hostname: &str) -> Option<RouteRow> = route;
}

writes! {
    fn add_event(workload_id: &str, at: DateTime<Utc>, kind: &str, message: &str) -> () = add_event;
    fn put_secret(user_id: &str, name: &str, sealed: &[u8], now: DateTime<Utc>) -> () = put_secret;
    fn delete_secret(user_id: &str, name: &str) -> bool = delete_secret;
    fn create_volume(id: &str, user_id: &str, name: &str, size: Memory, now: DateTime<Utc>) -> bool = create_volume;
    fn bind_volume(user_id: &str, name: &str, node: &str) -> () = bind_volume;
    fn delete_volume(user_id: &str, name: &str) -> bool = delete_volume;
    fn insert_route(route: &RouteRow) -> () = insert_route;
    fn delete_routes(target_id: &str) -> u64 = delete_routes;
}
