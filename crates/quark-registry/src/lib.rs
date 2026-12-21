//! An OCI registry for a single Quark server and its private persistent volume.
//! Merge [Registry::router] at the root. Management calls are trusted and require
//! authorization by the caller. Share clones of one handle per directory.

mod blobs;
mod distribution;
mod maintenance;
mod management;
mod manifests;

use async_trait::async_trait;
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use chrono::Utc;
use http::{StatusCode as Status, header::WWW_AUTHENTICATE};
pub use management::Resolved;
use quark_model::Retention;
use serde_json::json;
use sqlx::{
    SqliteConnection, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, RwLock};

/// Unverified credentials. Deliberately does not implement Debug.
pub enum Credentials {
    /// Username and API token from Docker.
    Basic {
        /// Login name.
        username: String,
        /// API token.
        password: String,
    },
    /// Raw bearer token.
    Bearer(String),
}

/// A verified registry principal.
#[derive(Debug, Clone)]
pub struct Identity {
    /// Namespace the principal can write.
    pub username: String,
    /// Allows catalog access and writes to any namespace.
    pub admin: bool,
    /// May publish blobs and manifests.
    pub push: bool,
    /// May remove published content. Upload cancellation only needs push.
    pub delete: bool,
    /// An audit label, never the credential itself.
    pub token_name: Option<String>,
}

/// The host checks token scope, expiry, status and revocation on every request.
#[async_trait]
pub trait Authenticator: Send + Sync {
    /// Return None for invalid credentials and an error for backend failures.
    async fn authenticate(&self, credentials: Credentials) -> Result<Option<Identity>>;

    /// Called after a distribution write commits, including on disconnected uploads.
    async fn changed(&self, _actor: &Identity, _repo: &str, _path: &str, _method: &http::Method) {}
}

/// Policy hooks must fail closed on lookup errors and must not reenter the registry.
#[async_trait]
pub trait Policy: Send + Sync {
    /// Byte limit for unique blob content linked to this owner.
    async fn quota(&self, owner: &str) -> Result<Option<u64>>;
    /// Count unfinished workloads using a bare tag or digest in this repository.
    async fn in_use(&self, repository: &str, reference: &str) -> Result<u32>;

    /// Count each workload only once if both its original tag and pinned digest match.
    async fn tag_usage(&self, repo: &str, tag: &str, digest: &str) -> Result<u32> {
        let by_tag = self.in_use(repo, tag).await?;
        Ok(by_tag.saturating_add(self.in_use(repo, digest).await?))
    }
}

/// Registry tuning. Durations are stored at microsecond precision.
#[derive(Clone, Debug)]
pub struct Config {
    /// Allow pulls without credentials.
    pub anonymous_pull: bool,
    /// Minimum age for collection, including unreferenced uploads and mounts.
    pub grace: Duration,
    /// Time since the last acknowledged chunk before abandoning a session.
    pub upload_timeout: Duration,
    /// Policy for repositories without an override.
    pub retention: Retention,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            anonymous_pull: false,
            grace: Duration::from_secs(3600),
            upload_timeout: Duration::from_secs(86400),
            retention: Retention::default(),
        }
    }
}

/// Registry operation result.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors suitable for mapping into either a Distribution or a Quark response.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Expected protocol or policy refusal.
    #[error("{message}")]
    Rejected {
        /// HTTP status.
        status: Status,
        /// Distribution error identifier.
        code: &'static str,
        /// Safe to display.
        message: String,
    },
    /// Host authentication or policy lookup failed.
    #[error("Registry policy is unavailable. Retry later.")]
    Unavailable,
    /// Registry database failed.
    #[error("Check the registry database. {0}")]
    Database(#[from] sqlx::Error),
    /// Embedded schema could not be applied.
    #[error("Check the registry migration log. {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    /// A second writer attempted to open the same directory.
    #[error("The registry volume is in use. Share the existing handle or stop the other writer.")]
    Locked,
    /// Metadata disappeared independently of the blob store.
    #[error("Restore the registry database before opening this nonempty blob directory.")]
    MissingDatabase,
    /// Storage failed.
    #[error("Check registry volume capacity and permissions. {0}")]
    Storage(#[from] std::io::Error),
    /// Corrupt internal metadata.
    #[error("Check the registry metadata. {0}")]
    Metadata(#[from] serde_json::Error),
    /// Response construction failed.
    #[error("Check registry response headers. {0}")]
    Response(#[from] http::Error),
}

fn reject(status: Status, code: &'static str, message: impl Into<String>) -> Error {
    Error::Rejected {
        status,
        code,
        message: message.into(),
    }
}
fn denied(message: impl Into<String>) -> Error {
    reject(Status::FORBIDDEN, "DENIED", message)
}
fn bad_digest() -> Error {
    reject(
        Status::BAD_REQUEST,
        "DIGEST_INVALID",
        "Supply a lowercase sha256 digest matching the content.",
    )
}
fn unknown_manifest() -> Error {
    reject(
        Status::NOT_FOUND,
        "MANIFEST_UNKNOWN",
        "Check the repository and manifest reference.",
    )
}
fn unknown_repo() -> Error {
    reject(
        Status::NOT_FOUND,
        "NAME_UNKNOWN",
        "Check the repository name.",
    )
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Error::Rejected {
                status,
                code,
                message,
            } => (status, code, message),
            e => {
                tracing::error!(error=%e,"Registry operation failed");
                (
                    Status::SERVICE_UNAVAILABLE,
                    "UNKNOWN",
                    "The registry is unavailable. Ask an administrator to check the data volume's free space, permissions and database.".into(),
                )
            }
        };
        let mut response = (
            status,
            Json(json!({"errors":[{"code":code,"message":message}]})),
        )
            .into_response();
        if status == Status::UNAUTHORIZED {
            response.headers_mut().insert(
                WWW_AUTHENTICATE,
                http::HeaderValue::from_static("Basic realm=\"quark\""),
            );
        }
        if status == Status::TOO_MANY_REQUESTS {
            response.headers_mut().insert(
                http::header::RETRY_AFTER,
                http::HeaderValue::from_static("1"),
            );
        }
        response
    }
}

/// Cloneable handle to storage, authentication, HTTP and maintenance.
#[derive(Clone)]
pub struct Registry(Arc<Inner>);
struct Inner {
    db: SqlitePool,
    root: PathBuf,
    auth: Arc<dyn Authenticator>,
    policy: Arc<dyn Policy>,
    config: Config,
    collection: RwLock<()>,
    uploads: Vec<Mutex<()>>,
    transfers: tokio::sync::Semaphore,
    _writer: std::fs::File,
}

fn now() -> i64 {
    Utc::now().timestamp_micros()
}
fn cutoff(at: i64, age: Duration) -> i64 {
    at.saturating_sub(i64::try_from(age.as_micros()).unwrap_or(i64::MAX))
}
fn owner(repo: &str) -> &str {
    repo.split('/').next().unwrap_or_default()
}

impl Registry {
    /// Create or reopen the registry in a dedicated directory.
    pub async fn open(
        root: impl AsRef<Path>,
        config: Config,
        auth: Arc<dyn Authenticator>,
        policy: Arc<dyn Policy>,
    ) -> Result<Self> {
        let root = root.as_ref().to_owned();
        for dir in ["uploads", "blobs"] {
            tokio::fs::create_dir_all(root.join(dir)).await?;
        }
        let writer = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("writer.lock"))?;
        writer.try_lock().map_err(|err| match err {
            std::fs::TryLockError::WouldBlock => Error::Locked,
            std::fs::TryLockError::Error(err) => err.into(),
        })?;
        // An accidentally detached database is not an empty registry. Never
        // let orphan cleanup erase the only copy of a populated volume.
        let populated = tokio::fs::read_dir(root.join("blobs"))
            .await?
            .next_entry()
            .await?
            .is_some();
        if populated && !root.join("registry.sqlite").try_exists()? {
            return Err(Error::MissingDatabase);
        }
        let opts = SqliteConnectOptions::new()
            .filename(root.join("registry.sqlite"))
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full);
        // Serialize metadata transitions, including quota checks. Body transfers
        // and whole-file hashing never hold the connection.
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        if populated
            && sqlx::query("SELECT 1 FROM sqlite_master WHERE type='table' AND name='blobs'")
                .fetch_optional(&db)
                .await?
                .is_none()
        {
            return Err(Error::MissingDatabase);
        }
        sqlx::migrate!().run(&db).await?;
        blobs::recover(&db, &root).await?;
        Ok(Self(Arc::new(Inner {
            db,
            root,
            auth,
            policy,
            config,
            collection: RwLock::new(()),
            transfers: tokio::sync::Semaphore::new(32),
            _writer: writer,
            uploads: (0..256).map(|_| Mutex::new(())).collect(),
        })))
    }

    fn blob_path(&self, digest: &str) -> PathBuf {
        self.0.root.join("blobs").join(digest)
    }
    fn upload_path(&self, id: &str) -> PathBuf {
        self.0.root.join("uploads").join(id)
    }
}

async fn push_repo(db: &mut SqliteConnection, repo: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO repositories(name,owner,pushed) VALUES(?,?,?)
         ON CONFLICT(name) DO UPDATE SET pushed=excluded.pushed",
    )
    .bind(repo)
    .bind(owner(repo))
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}
