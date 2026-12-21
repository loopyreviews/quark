//! Integrations: the domains services are published under, and what Quark keeps to publish
//! through them. The API token and the tunnel's token are sealed by the server before they get
//! here and only ever leave through [`IntegrationRow::sealed`].

use chrono::{DateTime, Utc};
use quark_model::{IntegrationScope, IntegrationStatus};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqliteConnection;

use crate::macros::{reads, writes};
use crate::{Result, StoreError, dt, from_json, ms, to_json};

/// The non-secret settings of an integration, stored as JSON in `config`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationConfig {
    /// The Cloudflare account of a `cloudflare` integration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The zone's name, like `example.com`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<String>,
    /// Lowercase, without a trailing dot.
    pub domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_id: Option<String>,
    /// Quark runs the tunnel's connector.
    #[serde(default)]
    pub connector: bool,
    /// Quark made the tunnel (rather than adopting one that was there), so it removes it.
    #[serde(default)]
    pub made_tunnel: bool,
}

/// One integration as stored.
#[derive(Clone, PartialEq)]
pub struct IntegrationRow {
    pub id: String,
    /// `cloudflare` or `domain`.
    pub kind: String,
    pub scope: IntegrationScope,
    /// The owner of a user's integration.
    pub user_id: Option<String>,
    pub name: String,
    pub config: IntegrationConfig,
    /// The tokens, sealed with the master key by the server.
    pub sealed: Vec<u8>,
    pub status: IntegrationStatus,
    pub message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for IntegrationRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IntegrationRow")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("scope", &self.scope)
            .field("user_id", &self.user_id)
            .field("name", &self.name)
            .field("config", &self.config)
            .field("status", &self.status)
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}

fn scope_str(s: IntegrationScope) -> &'static str {
    match s {
        IntegrationScope::Platform => "platform",
        IntegrationScope::User => "user",
    }
}

fn status_str(s: IntegrationStatus) -> &'static str {
    match s {
        IntegrationStatus::Pending => "pending",
        IntegrationStatus::Ready => "ready",
        IntegrationStatus::Error => "error",
    }
}

fn parse_scope(s: &str) -> Result<IntegrationScope> {
    match s {
        "platform" => Ok(IntegrationScope::Platform),
        "user" => Ok(IntegrationScope::User),
        other => Err(StoreError::Corrupt(format!(
            "integration scope \"{other}\""
        ))),
    }
}

fn parse_status(s: &str) -> Result<IntegrationStatus> {
    match s {
        "pending" => Ok(IntegrationStatus::Pending),
        "ready" => Ok(IntegrationStatus::Ready),
        "error" => Ok(IntegrationStatus::Error),
        other => Err(StoreError::Corrupt(format!(
            "integration status \"{other}\""
        ))),
    }
}

const COLUMNS: &str =
    "id, kind, scope, user_id, name, config, secret_enc, status, message, created_at, updated_at";

fn from_row(r: &sqlx::sqlite::SqliteRow) -> Result<IntegrationRow> {
    let config: String = r.try_get(5)?;
    let scope: String = r.try_get(2)?;
    let status: String = r.try_get(7)?;
    Ok(IntegrationRow {
        id: r.try_get(0)?,
        kind: r.try_get(1)?,
        scope: parse_scope(&scope)?,
        user_id: r.try_get(3)?,
        name: r.try_get(4)?,
        config: from_json("integration config", &config)?,
        sealed: r.try_get(6)?,
        status: parse_status(&status)?,
        message: r.try_get(8)?,
        created_at: dt(r.try_get(9)?)?,
        updated_at: dt(r.try_get(10)?)?,
    })
}

/// Adds an integration. A name the owner (or the platform) already uses is a conflict.
async fn insert(c: &mut SqliteConnection, row: &IntegrationRow) -> Result<()> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO integrations ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
    )))
    .bind(&row.id)
    .bind(&row.kind)
    .bind(scope_str(row.scope))
    .bind(&row.user_id)
    .bind(&row.name)
    .bind(to_json(&row.config))
    .bind(&row.sealed)
    .bind(status_str(row.status))
    .bind(&row.message)
    .bind(ms(row.created_at))
    .bind(ms(row.updated_at))
    .execute(c)
    .await?;
    Ok(())
}

async fn get(c: &mut SqliteConnection, id: &str) -> Result<Option<IntegrationRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM integrations WHERE id = ?1"
    )))
    .bind(id)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(from_row).transpose()
}

async fn all(c: &mut SqliteConnection) -> Result<Vec<IntegrationRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM integrations ORDER BY created_at, id"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(from_row).collect()
}

/// Replaces everything but the id, the owner and the creation time.
async fn update(c: &mut SqliteConnection, row: &IntegrationRow) -> Result<()> {
    let done = sqlx::query(
        "UPDATE integrations SET name = ?2, config = ?3, secret_enc = ?4, status = ?5, message = ?6, \
         updated_at = ?7 WHERE id = ?1",
    )
    .bind(&row.id)
    .bind(&row.name)
    .bind(to_json(&row.config))
    .bind(&row.sealed)
    .bind(status_str(row.status))
    .bind(&row.message)
    .bind(ms(row.updated_at))
    .execute(c)
    .await?;
    if done.rows_affected() == 0 {
        return Err(StoreError::NotFound("integration"));
    }
    Ok(())
}

/// Records how the integration is doing. Returns false when it is gone.
async fn set_status(
    c: &mut SqliteConnection,
    id: &str,
    status: IntegrationStatus,
    message: Option<&str>,
    now: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE integrations SET status = ?2, message = ?3, updated_at = ?4 WHERE id = ?1",
    )
    .bind(id)
    .bind(status_str(status))
    .bind(message)
    .bind(ms(now))
    .execute(c)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Removes an integration. Refused (as a reference error) while routes are published through it.
async fn delete(c: &mut SqliteConnection, id: &str) -> Result<bool> {
    Ok(sqlx::query("DELETE FROM integrations WHERE id = ?1")
        .bind(id)
        .execute(c)
        .await?
        .rows_affected()
        == 1)
}

/// How many hostnames are published through each integration, by id.
async fn hostname_counts(c: &mut SqliteConnection) -> Result<Vec<(String, u32)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT integration_id, count(*) FROM routes WHERE integration_id IS NOT NULL \
         GROUP BY integration_id",
    )
    .fetch_all(c)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, n)| (id, u32::try_from(n).unwrap_or(u32::MAX)))
        .collect())
}

reads! {
    /// One integration by id.
    fn integration(id: &str) -> Option<IntegrationRow> = get;
    /// Every integration, oldest first.
    fn integrations() -> Vec<IntegrationRow> = all;
    /// Published hostnames per integration id; integrations with none are left out.
    fn integration_hostnames() -> Vec<(String, u32)> = hostname_counts;
}

writes! {
    fn insert_integration(row: &IntegrationRow) -> () = insert;
    fn update_integration(row: &IntegrationRow) -> () = update;
    fn set_integration_status(id: &str, status: IntegrationStatus, message: Option<&str>, now: DateTime<Utc>) -> bool = set_status;
    fn delete_integration(id: &str) -> bool = delete;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RouteRow;
    use crate::testing::{at, store, t0};
    use crate::users::tests::user;
    use quark_model::Role;

    fn row(id: &str, user_id: Option<&str>, name: &str, domain: &str) -> IntegrationRow {
        IntegrationRow {
            id: id.into(),
            kind: "domain".into(),
            scope: if user_id.is_some() {
                IntegrationScope::User
            } else {
                IntegrationScope::Platform
            },
            user_id: user_id.map(Into::into),
            name: name.into(),
            config: IntegrationConfig {
                domain: domain.into(),
                ..IntegrationConfig::default()
            },
            sealed: vec![1, 2, 3],
            status: IntegrationStatus::Pending,
            message: None,
            created_at: t0(),
            updated_at: t0(),
        }
    }

    #[tokio::test]
    async fn round_trip_names_and_status() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Member).await;
        let a = row("int-aaaaaaaaaa", None, "main", "apps.example.com");
        s.insert_integration(&a).await.unwrap();
        assert_eq!(s.integration(&a.id).await.unwrap().unwrap(), a);
        assert!(
            !format!("{a:?}").contains("sealed"),
            "debug output leaves the tokens out"
        );

        // Names are unique per owner, and the platform counts as one owner.
        let e = s
            .insert_integration(&row("int-bbbbbbbbbb", None, "main", "b.example.com"))
            .await
            .unwrap_err();
        // The index is on an expression, so SQLite cannot name the column.
        assert!(e.conflict_field().is_some(), "{e}");
        s.insert_integration(&row(
            "int-cccccccccc",
            Some(&ada.id),
            "main",
            "ada.example.net",
        ))
        .await
        .unwrap();
        assert_eq!(s.integrations().await.unwrap().len(), 2);

        assert!(
            s.set_integration_status(&a.id, IntegrationStatus::Ready, Some("ok"), at(5))
                .await
                .unwrap()
        );
        let got = s.integration(&a.id).await.unwrap().unwrap();
        assert_eq!(got.status, IntegrationStatus::Ready);
        assert_eq!(got.message.as_deref(), Some("ok"));
        assert_eq!(got.updated_at, at(5));
        assert!(
            !s.set_integration_status("int-zzzzzzzzzz", IntegrationStatus::Ready, None, at(5))
                .await
                .unwrap()
        );

        let mut changed = got.clone();
        changed.config.tunnel_id = Some("t".into());
        changed.sealed = vec![9];
        s.update_integration(&changed).await.unwrap();
        assert_eq!(s.integration(&a.id).await.unwrap().unwrap(), changed);
        let mut missing = changed.clone();
        missing.id = "int-zzzzzzzzzz".into();
        assert!(matches!(
            s.update_integration(&missing).await,
            Err(StoreError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn published_routes_are_counted_and_hold_the_integration() {
        let s = store().await;
        let ada = user(&s, "ada", Role::Member).await;
        let a = row("int-aaaaaaaaaa", None, "main", "apps.example.com");
        s.insert_integration(&a).await.unwrap();
        s.insert_route(&RouteRow {
            hostname: "demo-ada.apps.example.com".into(),
            kind: "service".into(),
            target_id: "s-aaaaaaaaaa".into(),
            user_id: ada.id.clone(),
            public: true,
            integration_id: Some(a.id.clone()),
            dns_record_id: None,
            created_at: t0(),
        })
        .await
        .unwrap();
        assert_eq!(
            s.integration_hostnames().await.unwrap(),
            vec![(a.id.clone(), 1)]
        );
        assert!(matches!(
            s.delete_integration(&a.id).await,
            Err(StoreError::Reference(_))
        ));
        s.delete_routes("s-aaaaaaaaaa").await.unwrap();
        assert!(s.delete_integration(&a.id).await.unwrap());
        assert!(!s.delete_integration(&a.id).await.unwrap());
    }
}
