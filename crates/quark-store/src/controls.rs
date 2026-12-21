//! Controls: small pages of buttons for chosen jobs and services. The stored spec names its
//! targets by id; names in a manifest are swapped for ids before a control is written.

use chrono::{DateTime, Utc};
use quark_model::ControlSpec;
use sqlx::Row;
use sqlx::sqlite::SqliteConnection;

use crate::macros::{reads, writes};
use crate::{Result, dt, from_json, ms, opt_dt, to_json};

/// One control as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlRow {
    pub id: String,
    pub user_id: String,
    /// The owner's username.
    pub owner: String,
    pub spec: ControlSpec,
    /// The pipeline that created it, when it came from a manifest.
    pub pipeline: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// The version of the owner's profile picture, when they have one.
    pub owner_avatar: Option<String>,
}

/// What [`Store::insert_control`](crate::Store::insert_control) writes.
#[derive(Clone, Debug, PartialEq)]
pub struct NewControl {
    pub id: String,
    pub user_id: String,
    pub spec: ControlSpec,
    pub pipeline: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

const SELECT: &str = "SELECT c.id, c.user_id, u.username, c.spec, c.pipeline, c.expires_at, \
                      c.created_at, (SELECT a.version FROM avatars a WHERE a.user_id = u.id) \
                      FROM controls c JOIN users u ON u.id = c.user_id";

fn from_row(r: &sqlx::sqlite::SqliteRow) -> Result<ControlRow> {
    let spec: String = r.try_get(3)?;
    Ok(ControlRow {
        id: r.try_get(0)?,
        user_id: r.try_get(1)?,
        owner: r.try_get(2)?,
        spec: from_json("control spec", &spec)?,
        pipeline: r.try_get(4)?,
        expires_at: opt_dt(r.try_get(5)?)?,
        created_at: dt(r.try_get(6)?)?,
        owner_avatar: r.try_get(7)?,
    })
}

/// Adds a control. A name the owner already uses is a conflict on `name`.
async fn insert(c: &mut SqliteConnection, n: &NewControl) -> Result<()> {
    sqlx::query(
        "INSERT INTO controls (id, user_id, name, spec, pipeline, expires_at, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(&n.id)
    .bind(&n.user_id)
    .bind(&n.spec.name)
    .bind(to_json(&n.spec))
    .bind(&n.pipeline)
    .bind(n.expires_at.map(ms))
    .bind(ms(n.created_at))
    .execute(c)
    .await?;
    Ok(())
}

async fn get(c: &mut SqliteConnection, id: &str) -> Result<Option<ControlRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{SELECT} WHERE c.id = ?1")))
        .bind(id)
        .fetch_optional(c)
        .await?;
    row.as_ref().map(from_row).transpose()
}

async fn by_name(
    c: &mut SqliteConnection,
    user_id: &str,
    name: &str,
) -> Result<Option<ControlRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE c.user_id = ?1 AND c.name = ?2"
    )))
    .bind(user_id)
    .bind(name)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// A user's controls, or everyone's with `None`, newest first.
async fn list(c: &mut SqliteConnection, user_id: Option<&str>) -> Result<Vec<ControlRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE ?1 IS NULL OR c.user_id = ?1 ORDER BY c.created_at DESC, c.id DESC"
    )))
    .bind(user_id)
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

async fn of_pipeline(
    c: &mut SqliteConnection,
    user_id: &str,
    pipeline: &str,
) -> Result<Vec<ControlRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE c.user_id = ?1 AND c.pipeline = ?2 ORDER BY c.name"
    )))
    .bind(user_id)
    .bind(pipeline)
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

/// Controls whose time ran out by `now`.
async fn expired(c: &mut SqliteConnection, now: DateTime<Utc>) -> Result<Vec<ControlRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE c.expires_at IS NOT NULL AND c.expires_at <= ?1 ORDER BY c.expires_at"
    )))
    .bind(ms(now))
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

/// Removes a control and its routes. Returns false when there was no such control.
async fn delete(c: &mut SqliteConnection, id: &str) -> Result<bool> {
    sqlx::query("DELETE FROM routes WHERE target_id = ?1")
        .bind(id)
        .execute(&mut *c)
        .await?;
    Ok(sqlx::query("DELETE FROM controls WHERE id = ?1")
        .bind(id)
        .execute(c)
        .await?
        .rows_affected()
        == 1)
}

/// Puts `new` where any of `old` stands among the jobs of every control. A job that is run again
/// is a new job, and it is the one its controls look after from then on: a page whose Start began
/// a run has to be able to stop it. That goes for an admin's control over somebody else's job
/// too, so this looks at everyone's. Returns how many controls changed.
pub(crate) async fn follow(c: &mut SqliteConnection, old: &[String], new: &str) -> Result<u64> {
    if old.is_empty() {
        return Ok(0);
    }
    let mut changed = 0;
    for mut row in list(&mut *c, None).await? {
        if !row.spec.jobs.iter().any(|j| old.contains(j)) {
            continue;
        }
        let mut jobs: Vec<String> = Vec::with_capacity(row.spec.jobs.len());
        for j in std::mem::take(&mut row.spec.jobs) {
            let j = if old.contains(&j) { new.to_owned() } else { j };
            if !jobs.contains(&j) {
                jobs.push(j);
            }
        }
        row.spec.jobs = jobs;
        sqlx::query("UPDATE controls SET spec = ?1 WHERE id = ?2")
            .bind(to_json(&row.spec))
            .bind(&row.id)
            .execute(&mut *c)
            .await?;
        changed += 1;
    }
    Ok(changed)
}

async fn follow_job(c: &mut SqliteConnection, old: &str, new: &str) -> Result<u64> {
    follow(c, &[old.to_owned()], new).await
}

reads! {
    /// One control by id.
    fn control(id: &str) -> Option<ControlRow> = get;
    /// One of a user's controls by name.
    fn control_by_name(user_id: &str, name: &str) -> Option<ControlRow> = by_name;
    /// A user's controls, or everyone's with `None`, newest first.
    fn controls(user_id: Option<&str>) -> Vec<ControlRow> = list;
    /// The controls an apply of `pipeline` created.
    fn pipeline_controls(user_id: &str, pipeline: &str) -> Vec<ControlRow> = of_pipeline;
    /// Controls whose `ttl` has run out.
    fn expired_controls(now: DateTime<Utc>) -> Vec<ControlRow> = expired;
}

writes! {
    fn insert_control(control: &NewControl) -> () = insert;
    /// Removes a control and its routes.
    fn delete_control(id: &str) -> bool = delete;
    /// Has every control that looks after the job `old` look after `new`, the job that runs it
    /// again. Returns how many controls changed.
    fn controls_follow_job(old: &str, new: &str) -> u64 = follow_job;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::Role;

    fn spec(name: &str) -> ControlSpec {
        serde_json::from_value(serde_json::json!({
            "name": name, "services": ["s-aaaaaaaaaa"], "actions": ["stop", "start"],
        }))
        .unwrap()
    }

    /// A pipeline made only of controls or only of dashboards is listed like any other.
    #[tokio::test]
    async fn pipelines_of_only_parts_are_listed() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Member).await;
        s.insert_control(&NewControl {
            id: "c-aaaaaaaaaa".into(),
            user_id: ada.id.clone(),
            spec: spec("panel"),
            pipeline: Some("panels".into()),
            expires_at: None,
            created_at: at(2),
        })
        .await
        .unwrap();
        let board: quark_model::Dashboard = serde_json::from_value(serde_json::json!({
            "id": "d-aaaaaaaaaa", "owner": "ada", "builtin": false, "url": "", "embed_path": "",
            "spec": {"name": "board", "charts": []},
            "created_at": t0(), "updated_at": t0(),
        }))
        .unwrap();
        s.insert_dashboard(&ada.id, &board, Some("boards"))
            .await
            .unwrap();
        let names: Vec<String> = s
            .pipelines(Some(&ada.id))
            .await
            .unwrap()
            .into_iter()
            .map(|(_, name, _)| name)
            .collect();
        // Newest first.
        assert_eq!(names, ["panels", "boards"]);
    }

    #[tokio::test]
    async fn round_trip_pipelines_and_expiry() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Member).await;
        let grace = user(&s, "grace", Role::Member).await;
        let a = NewControl {
            id: "c-aaaaaaaaaa".into(),
            user_id: ada.id.clone(),
            spec: spec("panel"),
            pipeline: Some("nightly".into()),
            expires_at: Some(at(60)),
            created_at: t0(),
        };
        s.insert_control(&a).await.unwrap();
        let got = s.control(&a.id).await.unwrap().unwrap();
        assert_eq!(got.owner, "ada");
        assert_eq!(got.spec, a.spec);
        assert_eq!(
            s.control_by_name(&ada.id, "panel").await.unwrap(),
            Some(got.clone())
        );
        assert_eq!(s.control_by_name(&grace.id, "panel").await.unwrap(), None);

        let e = s
            .insert_control(&NewControl {
                id: "c-bbbbbbbbbb".into(),
                ..a.clone()
            })
            .await
            .unwrap_err();
        assert_eq!(e.conflict_field(), Some("name"));
        s.insert_control(&NewControl {
            id: "c-cccccccccc".into(),
            user_id: grace.id.clone(),
            pipeline: None,
            expires_at: None,
            created_at: at(1),
            ..a.clone()
        })
        .await
        .unwrap();

        assert_eq!(s.controls(None).await.unwrap().len(), 2);
        assert_eq!(s.controls(Some(&ada.id)).await.unwrap(), vec![got.clone()]);
        assert_eq!(
            s.pipeline_controls(&ada.id, "nightly").await.unwrap(),
            vec![got.clone()]
        );
        assert!(
            s.pipeline_controls(&ada.id, "other")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(s.expired_controls(at(59)).await.unwrap().is_empty());
        assert_eq!(s.expired_controls(at(60)).await.unwrap(), vec![got]);

        s.insert_route(&crate::RouteRow {
            hostname: "panel-ada.example.com".into(),
            kind: "control".into(),
            target_id: a.id.clone(),
            user_id: ada.id.clone(),
            public: false,
            integration_id: None,
            dns_record_id: None,
            created_at: t0(),
        })
        .await
        .unwrap();
        assert!(s.delete_control(&a.id).await.unwrap());
        assert!(
            s.routes_of(&a.id).await.unwrap().is_empty(),
            "its routes go with it"
        );
        assert!(!s.delete_control(&a.id).await.unwrap());
    }
}
