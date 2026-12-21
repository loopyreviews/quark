//! SQLite persistence for the Quark server.
//!
//! One [`Store`] handle, cheap to clone, over one database file in the server's data directory.
//! Every query is checked at run time (no database is needed to build), and every function takes
//! or returns model types or small row structs, never raw rows.
//!
//! # Connections
//!
//! SQLite allows one writer at a time. Rather than let several pooled connections race for the
//! write lock and answer `SQLITE_BUSY`, the store keeps exactly one writer connection, so writers
//! queue inside the process for that connection, and a small pool of read-only connections that
//! never wait on the writer thanks to WAL. Every write transaction starts with `BEGIN IMMEDIATE`, so
//! it holds the write lock from its first statement and cannot fail half way to upgrade a read lock.
//! The busy timeout only matters for checkpoints and for another process opening the same file.
//!
//! # Transactions
//!
//! Every function exists twice: as a method on [`Store`], which runs on its own (reads on a
//! reader, writes in a transaction of their own), and as a method on [`Tx`], for callers that
//! must change several things atomically or read what they are about to change. A [`Tx`] holds the
//! single writer, so keep it short and never await anything slow (a password hash, the cluster)
//! while holding one.
//!
//! # Times
//!
//! Times cross the boundary as `chrono::DateTime<Utc>` and are stored as integer milliseconds since
//! the Unix epoch. Functions take `now` from the caller instead of reading a clock, so tests and
//! the server's own clock decide what time it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::pool::PoolConnection;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
    SqliteSynchronous,
};
use sqlx::{Sqlite, Transaction};

mod error;
mod macros;

pub mod audit;
pub mod avatars;
pub mod controls;
pub mod dashboards;
pub mod devices;
pub mod housekeeping;
pub mod idempotency;
pub mod integrations;
pub mod invites;
pub mod jobs;
pub mod kv;
pub mod ledger;
pub mod mail;
pub mod nodes;
pub mod pods;
pub mod ports;
pub mod services;
pub mod sessions;
pub mod tokens;
pub mod users;
#[cfg(test)]
mod workload_tests;
pub mod workloads;

pub use audit::{AuditFilter, NewAuditEvent};
pub use avatars::AvatarRow;
pub use controls::{ControlRow, NewControl};
pub use devices::{DeviceRow, DeviceStatus, NewDeviceCode};
pub use error::{Result, StoreError};
pub use housekeeping::{Housekeeping, Retention};
pub use idempotency::Claim;
pub use integrations::{IntegrationConfig, IntegrationRow};
pub use invites::{InviteRow, NewInvite};
pub use jobs::{Back, Cancel, Ending, JobChanges, JobFilter, JobRow, NewJob, Requeue, Wait};
pub use ledger::{IntervalRow, NewInterval};
pub use mail::{EmailChangeRow, MailSettingsRow, NewEmailChange};
pub use nodes::{NodeReport, NodeRow, NodeSettings};
pub use pods::{NewPod, PodKind, PodRow};
pub use services::{Desired, NewService, ServiceFilter, ServiceRow, SpecChange};
pub use sessions::{NewSession, SessionRow};
pub use tokens::{NewToken, TokenRow};
pub use users::{NewUser, UnfinishedWork, UserChanges, UserRow};
pub use workloads::{RouteRow, SecretRow, VolumeRow};

/// The database file's name inside the data directory.
pub const DB_FILE: &str = "quark.db";

/// How many read-only connections the pool keeps at most.
const READERS: u32 = 8;

/// How long SQLite waits on a lock held by someone else before answering `SQLITE_BUSY`. Inside the
/// process the single writer makes this a backstop for checkpoints and for a second process.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a caller waits for the writer (or a reader) before giving up. Long, because a write
/// waiting here is queued behind other writes, not stuck.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(30);

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// The handle to the database. Clone it freely; clones share the connections.
#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

struct Inner {
    write: SqlitePool,
    read: SqlitePool,
    path: PathBuf,
    /// Keeps a temporary database's directory alive for as long as any clone of the store.
    _temp: Option<tempfile::TempDir>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("path", &self.inner.path)
            .finish()
    }
}

impl Store {
    /// Opens (creating it if needed) the database in `data_dir` and brings its schema up to date.
    pub async fn open(data_dir: &Path) -> Result<Store> {
        std::fs::create_dir_all(data_dir).map_err(|source| StoreError::Open {
            path: data_dir.to_path_buf(),
            message: source.to_string(),
        })?;
        Store::open_file(&data_dir.join(DB_FILE), None).await
    }

    /// A fresh database in a temporary directory that is removed when the last clone is dropped.
    /// For tests: it behaves exactly like a real one, WAL and all, which an in-memory database
    /// shared between connections would not.
    pub async fn open_temp() -> Result<Store> {
        let dir = tempfile::tempdir().map_err(|source| StoreError::Open {
            path: std::env::temp_dir(),
            message: source.to_string(),
        })?;
        let path = dir.path().join(DB_FILE);
        Store::open_file(&path, Some(dir)).await
    }

    async fn open_file(path: &Path, temp: Option<tempfile::TempDir>) -> Result<Store> {
        let open_err = |e: sqlx::Error| StoreError::Open {
            path: path.to_path_buf(),
            message: e.to_string(),
        };
        let base = SqliteConnectOptions::new()
            .filename(path)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT);

        let write = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            // The writer is the only connection that may change the file; keep it for good.
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(base.clone().create_if_missing(true))
            .await
            .map_err(open_err)?;
        MIGRATOR.run(&write).await.map_err(StoreError::Migrate)?;

        let read = SqlitePoolOptions::new()
            .max_connections(READERS)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            // No reaper: SQLite connections need no recycling, and a reaper's timer would make a
            // paused test clock jump whenever the runtime waits on the database.
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(base.read_only(true))
            .await
            .map_err(open_err)?;

        Ok(Store {
            inner: Arc::new(Inner {
                write,
                read,
                path: path.to_path_buf(),
                _temp: temp,
            }),
        })
    }

    /// The database file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Starts a write transaction. It holds the single writer until it is committed or dropped
    /// (dropping rolls back).
    pub async fn begin(&self) -> Result<Tx> {
        let tx = self.inner.write.begin_with("BEGIN IMMEDIATE").await?;
        Ok(Tx { tx })
    }

    /// Checks that the database answers a query, for readiness probes.
    pub async fn ping(&self) -> Result<()> {
        let mut c = self.reader().await?;
        sqlx::query("SELECT 1").execute(&mut *c).await?;
        Ok(())
    }

    /// Waits for running queries and closes every connection. Later calls fail.
    pub async fn close(&self) {
        self.inner.read.close().await;
        self.inner.write.close().await;
    }

    pub(crate) async fn reader(&self) -> Result<PoolConnection<Sqlite>> {
        Ok(self.inner.read.acquire().await?)
    }
}

/// A write transaction. Commit it, or drop it to roll back.
pub struct Tx {
    tx: Transaction<'static, Sqlite>,
}

impl Tx {
    pub async fn commit(self) -> Result<()> {
        Ok(self.tx.commit().await?)
    }

    pub async fn rollback(self) -> Result<()> {
        Ok(self.tx.rollback().await?)
    }

    /// The connection, for queries this crate does not offer yet.
    pub fn conn(&mut self) -> &mut SqliteConnection {
        &mut self.tx
    }
}

/// Milliseconds since the Unix epoch, the way times are stored.
pub(crate) fn ms(t: DateTime<Utc>) -> i64 {
    t.timestamp_millis()
}

/// A stored time back as a `DateTime`. Out-of-range values mean the file was written by something
/// other than this crate.
pub(crate) fn dt(ms: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(ms)
        .ok_or_else(|| StoreError::Corrupt(format!("time {ms} is out of range")))
}

pub(crate) fn opt_dt(ms: Option<i64>) -> Result<Option<DateTime<Utc>>> {
    ms.map(dt).transpose()
}

pub(crate) fn from_json<T: serde::de::DeserializeOwned>(what: &str, s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|e| StoreError::Corrupt(format!("{what}: {e}")))
}

pub(crate) fn to_json<T: serde::Serialize>(v: &T) -> String {
    // The values stored are model types whose serialisation cannot fail (no maps with non-string
    // keys, no foreign Serialize impls that error).
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use chrono::TimeZone;

    pub async fn store() -> Store {
        Store::open_temp().await.unwrap()
    }

    pub fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 20, 9, 0, 0).unwrap()
    }

    pub fn at(secs: i64) -> DateTime<Utc> {
        t0() + chrono::Duration::seconds(secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn opens_migrates_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).await.unwrap();
        s.ping().await.unwrap();
        s.kv_put("k", "v", testing::t0()).await.unwrap();
        s.close().await;
        let s = Store::open(dir.path()).await.unwrap();
        assert_eq!(s.kv_get("k").await.unwrap().as_deref(), Some("v"));
    }

    #[tokio::test]
    async fn a_database_that_took_a_later_migration_first_takes_the_earlier_ones() {
        // 0030 shipped before 0020 and the ones after it did, so installations exist that have
        // it and not them. They must upgrade like any other.
        let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let shipped_first = tempfile::tempdir().unwrap();
        for name in ["0001_init.sql", "0002_workloads.sql", "0030_dashboards.sql"] {
            std::fs::copy(all.join(name), shipped_first.path().join(name)).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(dir.path().join(DB_FILE))
                    .create_if_missing(true)
                    .foreign_keys(true),
            )
            .await
            .unwrap();
        sqlx::migrate::Migrator::new(shipped_first.path())
            .await
            .unwrap()
            .run(&pool)
            .await
            .unwrap();
        pool.close().await;

        let s = Store::open(dir.path()).await.unwrap();
        // What the migrations numbered in between added is there.
        assert!(s.gateway_ports().await.unwrap().is_empty());
        assert!(
            s.assign_gateway_ports(31000, 31001, testing::t0())
                .await
                .unwrap()
                .is_empty()
        );
        s.close().await;
        // And opening once more changes nothing.
        Store::open(dir.path()).await.unwrap().ping().await.unwrap();
    }

    #[tokio::test]
    async fn jobs_already_replaced_in_their_pipeline_are_marked_when_the_column_arrives() {
        // Before 0003 every job a pipeline ever had stayed the pipeline's. An installation that
        // upgrades has such pipelines, and reads them right from the first start.
        let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let before = tempfile::tempdir().unwrap();
        for entry in std::fs::read_dir(&all).unwrap().flatten() {
            let name = entry.file_name();
            if name != "0003_superseded_jobs.sql" {
                std::fs::copy(entry.path(), before.path().join(name)).unwrap();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(dir.path().join(DB_FILE))
                    .create_if_missing(true)
                    .foreign_keys(true),
            )
            .await
            .unwrap();
        sqlx::migrate::Migrator::new(before.path())
            .await
            .unwrap()
            .run(&pool)
            .await
            .unwrap();
        for user in ["u-grace", "u-ada"] {
            sqlx::query(
                "INSERT INTO users (id, username, display_name, role, created_at, updated_at) \
                 VALUES (?1, ?1, ?1, 'member', 0, 0)",
            )
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        }
        let spec = |name: &str, pipeline: Option<&str>| {
            serde_json::json!({
                "name": name, "image": "registry.example.com/team/work:1", "pipeline": pipeline,
                "resources": {"cpu": "1", "memory": "1Gi"},
            })
            .to_string()
        };
        // (id, owner, pipeline, name, submitted at)
        for (id, user, pipeline, name, at) in [
            ("j-prep", "u-grace", Some("exp"), "prep", 1_000),
            ("j-train", "u-grace", Some("exp"), "train", 1_000),
            ("j-train-2", "u-grace", Some("exp"), "train", 2_000),
            ("j-train-3", "u-grace", Some("exp"), "train", 3_000),
            // Submitted in the same millisecond: the later id is the newer.
            ("j-eval-a", "u-grace", Some("exp"), "eval", 3_000),
            ("j-eval-b", "u-grace", Some("exp"), "eval", 3_000),
            ("j-loose", "u-grace", None, "train", 9_000),
            ("j-other", "u-grace", Some("other"), "train", 9_000),
            ("j-ada", "u-ada", Some("exp"), "train", 9_000),
        ] {
            sqlx::query(
                "INSERT INTO jobs (id, user_id, name, pipeline, spec, state, priority, resources, \
                 cu_rate, max_runtime, submitted_at) \
                 VALUES (?, ?, ?, ?, ?, 'succeeded', 1, '{\"cpu\":\"1\",\"memory\":\"1Gi\"}', 1.0, 3600, ?)",
            )
            .bind(id)
            .bind(user)
            .bind(name)
            .bind(pipeline)
            .bind(spec(name, pipeline))
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
        }
        pool.close().await;

        let s = Store::open(dir.path()).await.unwrap();
        let ids = |jobs: Vec<JobRow>| jobs.into_iter().map(|j| j.id).collect::<Vec<_>>();
        assert_eq!(
            ids(s.current_pipeline_jobs("u-grace", "exp").await.unwrap()),
            ["j-prep", "j-eval-b", "j-train-3"]
        );
        assert_eq!(s.pipeline_jobs("u-grace", "exp").await.unwrap().len(), 6);
        assert_eq!(
            ids(s.current_pipeline_jobs("u-grace", "other").await.unwrap()),
            ["j-other"]
        );
        assert_eq!(
            ids(s.current_pipeline_jobs("u-ada", "exp").await.unwrap()),
            ["j-ada"]
        );
        assert!(s.job_by_id("j-loose").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn pragmas_are_set() {
        let s = testing::store().await;
        let mut tx = s.begin().await.unwrap();
        let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
            .fetch_one(tx.conn())
            .await
            .unwrap();
        let (fk,): (i64,) = sqlx::query_as("PRAGMA foreign_keys")
            .fetch_one(tx.conn())
            .await
            .unwrap();
        let (sync,): (i64,) = sqlx::query_as("PRAGMA synchronous")
            .fetch_one(tx.conn())
            .await
            .unwrap();
        assert_eq!(mode, "wal");
        assert_eq!(fk, 1);
        assert_eq!(sync, 1, "NORMAL");
    }

    #[tokio::test]
    async fn readers_cannot_write() {
        let s = testing::store().await;
        let mut c = s.reader().await.unwrap();
        let r = sqlx::query("INSERT INTO kv (key, value, updated_at) VALUES ('a', 'b', 0)")
            .execute(&mut *c)
            .await;
        assert!(r.is_err());
    }

    #[tokio::test]
    async fn a_dropped_transaction_rolls_back() {
        let s = testing::store().await;
        {
            let mut tx = s.begin().await.unwrap();
            tx.kv_put("k", "v", testing::t0()).await.unwrap();
        }
        assert_eq!(s.kv_get("k").await.unwrap(), None);
    }

    #[tokio::test]
    async fn many_concurrent_writers_and_readers_never_see_busy() {
        let s = testing::store().await;
        let mut tasks = Vec::new();
        for i in 0..32 {
            let s = s.clone();
            tasks.push(tokio::spawn(async move {
                for j in 0..20 {
                    let key = format!("k{i}-{j}");
                    // Half the writers use an explicit transaction that reads then writes, the
                    // pattern that deadlocks without BEGIN IMMEDIATE.
                    if j % 2 == 0 {
                        let mut tx = s.begin().await?;
                        let _ = tx.kv_get(&key).await?;
                        tx.kv_put(&key, "x", testing::t0()).await?;
                        tx.commit().await?;
                    } else {
                        s.kv_put(&key, "y", testing::t0()).await?;
                    }
                    s.kv_get(&key).await?;
                }
                Ok::<_, StoreError>(())
            }));
        }
        for t in tasks {
            t.await.unwrap().unwrap();
        }
        let mut c = s.reader().await.unwrap();
        let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM kv")
            .fetch_one(&mut *c)
            .await
            .unwrap();
        assert_eq!(n, 32 * 20);
    }
}
