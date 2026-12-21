//! Nodes as Quark knows them: what the cluster reports, and the admin's pool, reserve and switch.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use quark_model::{NodeInfo, Resources, Runtime};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::{Result, dt, from_json, ms, opt_dt, to_json};

/// A node as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeRow {
    pub name: String,
    pub pool: String,
    /// Quark's own switch, apart from the cluster's cordon.
    pub schedulable: bool,
    /// The admin's reserve; `None` uses the platform default.
    pub reserve: Option<Resources>,
    pub ready: bool,
    pub cordoned: bool,
    pub capacity: Resources,
    pub allocatable: Resources,
    pub other: Resources,
    pub runtimes: Vec<Runtime>,
    pub labels: BTreeMap<String, String>,
    pub info: NodeInfo,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub gone_at: Option<DateTime<Utc>>,
}

/// What the cluster reports about a node.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeReport {
    pub name: String,
    pub ready: bool,
    pub cordoned: bool,
    pub capacity: Resources,
    pub allocatable: Resources,
    pub other: Resources,
    pub runtimes: Vec<Runtime>,
    pub labels: BTreeMap<String, String>,
    pub info: NodeInfo,
    /// The pool label on the node, used when Quark first sees it.
    pub pool: Option<String>,
}

const COLUMNS: &str = "name, pool, schedulable, reserve, ready, cordoned, capacity, allocatable, \
    other, runtimes, labels, info, first_seen_at, last_seen_at, gone_at";

fn from_row(r: &SqliteRow) -> Result<NodeRow> {
    let reserve: Option<String> = r.try_get(3)?;
    let s = |i: usize| -> Result<String> { Ok(r.try_get(i)?) };
    Ok(NodeRow {
        name: r.try_get(0)?,
        pool: r.try_get(1)?,
        schedulable: r.try_get(2)?,
        reserve: reserve.map(|v| from_json("node reserve", &v)).transpose()?,
        ready: r.try_get(4)?,
        cordoned: r.try_get(5)?,
        capacity: from_json("node capacity", &s(6)?)?,
        allocatable: from_json("node allocatable", &s(7)?)?,
        other: from_json("node other", &s(8)?)?,
        runtimes: from_json("node runtimes", &s(9)?)?,
        labels: from_json("node labels", &s(10)?)?,
        info: from_json("node info", &s(11)?)?,
        first_seen_at: dt(r.try_get(12)?)?,
        last_seen_at: dt(r.try_get(13)?)?,
        gone_at: opt_dt(r.try_get(14)?)?,
    })
}

/// Every node Quark has seen, those that left included.
async fn all(c: &mut SqliteConnection) -> Result<Vec<NodeRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM nodes ORDER BY name"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

async fn by_name(c: &mut SqliteConnection, name: &str) -> Result<Option<NodeRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM nodes WHERE name = ?"
    )))
    .bind(name)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// Records what the cluster reports, keeping the admin's settings.
async fn report(c: &mut SqliteConnection, n: &NodeReport, now: DateTime<Utc>) -> Result<()> {
    sqlx::query(
        "INSERT INTO nodes (name, pool, ready, cordoned, capacity, allocatable, other, runtimes, \
         labels, info, first_seen_at, last_seen_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (name) DO UPDATE SET ready = excluded.ready, cordoned = excluded.cordoned, \
         capacity = excluded.capacity, allocatable = excluded.allocatable, other = excluded.other, \
         runtimes = excluded.runtimes, labels = excluded.labels, info = excluded.info, \
         last_seen_at = excluded.last_seen_at, gone_at = NULL",
    )
    .bind(&n.name)
    .bind(n.pool.as_deref().unwrap_or(quark_model::DEFAULT_POOL))
    .bind(n.ready)
    .bind(n.cordoned)
    .bind(to_json(&n.capacity))
    .bind(to_json(&n.allocatable))
    .bind(to_json(&n.other))
    .bind(to_json(&n.runtimes))
    .bind(to_json(&n.labels))
    .bind(to_json(&n.info))
    .bind(ms(now))
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(())
}

/// Marks every present node not in `names` as gone. Returns the ones that just left.
async fn mark_gone(
    c: &mut SqliteConnection,
    names: &[String],
    now: DateTime<Utc>,
) -> Result<Vec<String>> {
    let present: Vec<(String,)> = sqlx::query_as("SELECT name FROM nodes WHERE gone_at IS NULL")
        .fetch_all(&mut *c)
        .await?;
    let mut left = Vec::new();
    for (name,) in present {
        if !names.contains(&name) {
            sqlx::query("UPDATE nodes SET gone_at = ?, ready = 0 WHERE name = ?")
                .bind(ms(now))
                .bind(&name)
                .execute(&mut *c)
                .await?;
            left.push(name);
        }
    }
    Ok(left)
}

/// The admin's settings for a node.
#[derive(Clone, Debug, Default)]
pub struct NodeSettings {
    pub schedulable: Option<bool>,
    pub pool: Option<String>,
    /// `Some(None)` returns to the platform default.
    pub reserve: Option<Option<Resources>>,
}

async fn configure(c: &mut SqliteConnection, name: &str, s: &NodeSettings) -> Result<bool> {
    let Some(node) = by_name(&mut *c, name).await? else {
        return Ok(false);
    };
    let reserve = match &s.reserve {
        Some(r) => *r,
        None => node.reserve,
    };
    sqlx::query("UPDATE nodes SET schedulable = ?, pool = ?, reserve = ? WHERE name = ?")
        .bind(s.schedulable.unwrap_or(node.schedulable))
        .bind(s.pool.as_deref().unwrap_or(&node.pool))
        .bind(reserve.map(|r| to_json(&r)))
        .bind(name)
        .execute(c)
        .await?;
    Ok(true)
}

reads! {
    fn nodes() -> Vec<NodeRow> = all;
    fn node_by_name(name: &str) -> Option<NodeRow> = by_name;
}

writes! {
    fn report_node(node: &NodeReport, now: DateTime<Utc>) -> () = report;
    fn mark_nodes_gone(present: &[String], now: DateTime<Utc>) -> Vec<String> = mark_gone;
    fn configure_node(name: &str, settings: &NodeSettings) -> bool = configure;
}
