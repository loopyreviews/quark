//! Owner-scoped dashboards and the small projections needed by the metrics collector.
use crate::{
    Result, StoreError, dt, from_json,
    macros::{reads, writes},
    ms, to_json,
};
use chrono::{DateTime, Utc};
use quark_model::{Dashboard, DashboardSpec};
use sqlx::{Row, SqliteConnection};

reads! {
    /// Stored definitions without deployment-specific links. Optionally filter by pipeline.
    fn dashboards(user: &str, pipeline: Option<&str>) -> Vec<Dashboard> = list;
    /// Fetch one stored dashboard by id or name within its owner's account.
    fn dashboard(user: &str, key: &str) -> Option<Dashboard> = by_key;
    /// Workload ids, pipeline names and creation times for built-in dashboards.
    fn dashboard_targets(user: &str) -> Vec<DashboardTargetRow> = targets;
    /// Job and live service counts by owner and state.
    fn workload_counts() -> Vec<(String, String, String, i64)> = counts;
    /// Lifetime ledger totals for closed runs by username.
    fn settled_units() -> Vec<(String, f64)> = settled;
    /// Total across attempts and replicas, only for workloads with admitted pods.
    fn running_units(now: DateTime<Utc>) -> Vec<(String, f64)> = running;
}
writes! {
    /// Add a definition. A duplicate name within an account is a conflict.
    fn insert_dashboard(user: &str, d: &Dashboard, pipeline: Option<&str>) -> () = insert;
    /// Change a definition, preserving its creation time and manifest membership.
    fn update_dashboard(user: &str, id: &str, spec: &DashboardSpec, now: DateTime<Utc>) -> () = update;
    /// Delete one stored dashboard.
    fn delete_dashboard(user: &str, id: &str) -> () = delete;
    /// Remove just the dashboards created by this pipeline.
    fn delete_pipeline_dashboards(user: &str, pipeline: &str) -> () = remove;
}

fn definition(r: &sqlx::sqlite::SqliteRow) -> Result<Dashboard> {
    Ok(Dashboard {
        id: r.try_get(0)?,
        owner: r.try_get(1)?,
        spec: from_json("dashboard", r.try_get(2)?)?,
        builtin: false,
        url: String::new(),
        embed_path: String::new(),
        created_at: dt(r.try_get(3)?)?,
        updated_at: dt(r.try_get(4)?)?,
    })
}

async fn by_key(c: &mut SqliteConnection, user: &str, key: &str) -> Result<Option<Dashboard>> {
    sqlx::query(
        "SELECT d.id,u.username,d.spec,d.created_at,d.updated_at FROM dashboards d
        JOIN users u ON u.id=d.user_id WHERE d.user_id=?1 AND d.builtin=0
        AND (d.id=?2 OR d.name=?2)",
    )
    .bind(user)
    .bind(key)
    .fetch_optional(c)
    .await?
    .as_ref()
    .map(definition)
    .transpose()
}

async fn list(
    c: &mut SqliteConnection,
    user: &str,
    pipeline: Option<&str>,
) -> Result<Vec<Dashboard>> {
    let rows = sqlx::query(
        "SELECT d.id,u.username,d.spec,d.created_at,d.updated_at FROM dashboards d
        JOIN users u ON u.id=d.user_id WHERE d.user_id=?1 AND d.builtin=0
        AND (?2 IS NULL OR d.pipeline=?2) ORDER BY d.name",
    )
    .bind(user)
    .bind(pipeline)
    .fetch_all(c)
    .await?;
    rows.iter().map(definition).collect()
}

async fn insert(
    c: &mut SqliteConnection,
    user: &str,
    d: &Dashboard,
    pipeline: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO dashboards(id,user_id,name,spec,grafana_uid,created_at,updated_at,pipeline)
        VALUES(?1,?2,?3,?4,?1,?5,?5,?6)",
    )
    .bind(&d.id)
    .bind(user)
    .bind(&d.spec.name)
    .bind(to_json(&d.spec))
    .bind(ms(d.created_at))
    .bind(pipeline)
    .execute(c)
    .await?;
    Ok(())
}
async fn update(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
    spec: &DashboardSpec,
    now: DateTime<Utc>,
) -> Result<()> {
    let changed = sqlx::query(
        "UPDATE dashboards SET name=?3,spec=?4,updated_at=?5
         WHERE id=?1 AND user_id=?2 AND builtin=0",
    )
    .bind(id)
    .bind(user)
    .bind(&spec.name)
    .bind(to_json(spec))
    .bind(ms(now))
    .execute(c)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(StoreError::NotFound("dashboard"));
    }
    Ok(())
}
async fn delete(c: &mut SqliteConnection, user: &str, id: &str) -> Result<()> {
    let changed = sqlx::query("DELETE FROM dashboards WHERE id=?1 AND user_id=?2 AND builtin=0")
        .bind(id)
        .bind(user)
        .execute(c)
        .await?;
    if changed.rows_affected() == 0 {
        return Err(StoreError::NotFound("dashboard"));
    }
    Ok(())
}
async fn remove(c: &mut SqliteConnection, user: &str, pipeline: &str) -> Result<()> {
    sqlx::query("DELETE FROM dashboards WHERE user_id=?1 AND pipeline=?2 AND builtin=0")
        .bind(user)
        .bind(pipeline)
        .execute(c)
        .await?;
    Ok(())
}

/// Workload identity without loading historical job specs.
pub struct DashboardTargetRow {
    /// Job or service id.
    pub id: String,
    /// Manifest group, if any.
    pub pipeline: Option<String>,
    /// Submission time.
    pub created_at: DateTime<Utc>,
}
async fn targets(c: &mut SqliteConnection, user: &str) -> Result<Vec<DashboardTargetRow>> {
    let rows = sqlx::query(
        "SELECT id,pipeline,submitted_at FROM jobs WHERE user_id=?1 UNION ALL
         SELECT id,pipeline,created_at FROM services WHERE user_id=?1 AND deleted_at IS NULL
         ORDER BY 3 DESC",
    )
    .bind(user)
    .fetch_all(c)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(DashboardTargetRow {
                id: r.try_get(0)?,
                pipeline: r.try_get(1)?,
                created_at: dt(r.try_get(2)?)?,
            })
        })
        .collect()
}
async fn counts(c: &mut SqliteConnection) -> Result<Vec<(String, String, String, i64)>> {
    Ok(sqlx::query_as(
        "SELECT 'job',u.username,j.state,count(*) FROM jobs j JOIN users u ON j.user_id=u.id
         GROUP BY j.user_id,j.state UNION ALL
         SELECT 'service',u.username,s.state,count(*) FROM services s JOIN users u ON s.user_id=u.id
         WHERE s.deleted_at IS NULL GROUP BY s.user_id,s.state",
    )
    .fetch_all(c)
    .await?)
}
async fn settled(c: &mut SqliteConnection) -> Result<Vec<(String, f64)>> {
    Ok(sqlx::query_as(
        "SELECT username,coalesce(units,0.0) FROM users LEFT JOIN settled_cu ON users.id=settled_cu.user_id",
    ).fetch_all(c).await?)
}
async fn running(c: &mut SqliteConnection, now: DateTime<Utc>) -> Result<Vec<(String, f64)>> {
    Ok(sqlx::query_as(
        "SELECT workload_id,sum(cu_rate * max(0,coalesce(ended_at,?1)-started_at) / 3600000.0)
        FROM usage_intervals WHERE workload_id IN (SELECT workload_id FROM pods WHERE ended_at IS NULL)
        GROUP BY workload_id",
    ).bind(ms(now)).fetch_all(c).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewInterval, PodKind, Store, users::tests::user};
    use quark_model::Role;

    #[tokio::test]
    async fn settled_totals_survive_replays_and_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).await.unwrap();
        let u = user(&s, "ada", Role::Member).await;
        let now = Utc::now();
        let mut interval = NewInterval {
            pod_uid: "worker".into(),
            user_id: u.id,
            kind: PodKind::Job,
            workload_id: "train".into(),
            node: "worker".into(),
            resources: Default::default(),
            cu_rate: 2.,
            started_at: now - chrono::Duration::minutes(30),
            ended_at: None,
            seen_at: now,
        };
        assert!(s.open_interval(&interval).await.unwrap());
        assert_eq!(s.settled_units().await.unwrap()[0].1, 0.);
        assert!(s.close_interval("worker", now).await.unwrap());
        assert!(!s.close_interval("worker", now).await.unwrap());
        assert_eq!(s.settled_units().await.unwrap()[0].1, 1.);
        interval.pod_uid = "other".into();
        interval.ended_at = Some(now);
        assert!(s.open_interval(&interval).await.unwrap());
        assert!(!s.open_interval(&interval).await.unwrap());
        s.close().await;
        let s = Store::open(dir.path()).await.unwrap();
        assert_eq!(s.settled_units().await.unwrap(), [("ada".to_owned(), 2.)]);
    }
}
