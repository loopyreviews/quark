//! The application state every handler and background task shares.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, Mutex, RwLock};

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use quark_model::{Policy, Role, Settings, User};
use quark_store::{Store, UserRow};
use tokio::sync::watch;

use crate::auth::limiter::Limiter;
use crate::auth::password::Passwords;
use crate::clock::Clock;
use crate::cluster::ClusterHandle;
use crate::config::Config;
use crate::control::{Live, Wake};
use crate::ext::{Extensions, Module};
use crate::hub::Hub;
use crate::keys::Keys;
use crate::seams::Seams;

/// The `kv` key holding the master key's fingerprint.
const KEY_FINGERPRINT: &str = "master_key_fingerprint";

/// Cheap to clone; every clone is the same state.
#[derive(Clone)]
pub struct AppState(pub(crate) Arc<Inner>);

pub struct Inner {
    pub store: Store,
    pub config: Config,
    pub cluster: ClusterHandle,
    pub hub: Hub,
    pub keys: Keys,
    pub clock: Arc<dyn Clock>,
    pub passwords: Passwords,
    pub limiter: Limiter,
    /// Email: the mailer in use and where its settings came from.
    pub mail: crate::mail::Mail,
    pub token_use: TokenUse,
    /// Nudges for the controllers: a handler that changes work wakes the controller that acts on
    /// it instead of waiting for its timer.
    pub wake: Wake,
    /// Held while a snapshot is taken and admissions are written, so the scheduler and the
    /// services controller never both place work against the same free room.
    pub admission: tokio::sync::Mutex<()>,
    /// What the nodes controller last read from the metrics API. A cache; never stored.
    pub live: Live,
    /// The places later modules attach to. See [`crate::seams`].
    pub seams: Seams,
    /// The optional modules, in the order [`crate::ext::all`] lists them.
    pub modules: Vec<Arc<dyn Module>>,
    /// State the modules keep for themselves, by type.
    pub extensions: Extensions,
    settings: RwLock<Arc<Settings>>,
    shutdown: watch::Sender<bool>,
}

impl Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

/// What [`AppState::new`] needs.
pub struct Parts {
    pub store: Store,
    pub config: Config,
    pub cluster: ClusterHandle,
    pub clock: Arc<dyn Clock>,
}

/// What happened while the state was set up that the caller may want to show.
#[derive(Debug, Default)]
pub struct Startup {
    /// The setup token, when the server generated one because none was configured and the
    /// platform has no admin yet. Log it once.
    pub generated_setup_token: Option<String>,
}

impl AppState {
    /// Builds the state: checks the master key against the data directory, loads the settings and
    /// prepares first-run setup.
    pub async fn new(parts: Parts) -> anyhow::Result<(AppState, Startup)> {
        let keys = Keys::new(parts.config.master_key.0);
        let now = parts.clock.now();

        let fingerprint = keys.fingerprint();
        let stored = parts.store.kv_get(KEY_FINGERPRINT).await?;
        match stored {
            None => {
                parts
                    .store
                    .kv_put(KEY_FINGERPRINT, &fingerprint, now)
                    .await?
            }
            Some(f) if f == fingerprint => {}
            Some(_) => anyhow::bail!(
                "QUARK_MASTER_KEY is not the key this data directory was set up with, so the secrets \
                 stored in it cannot be opened. Start the server with the original key."
            ),
        }

        let settings = parts
            .store
            .settings()
            .await
            .context("cannot read the platform settings")?;
        let (shutdown, _) = watch::channel(false);
        let seams = Seams::default();
        let extensions = Extensions::default();
        let modules = crate::ext::all(&parts.config);
        let mail = crate::mail::Mail::new(&parts.config)?;
        for m in &modules {
            m.register(&seams, &extensions);
        }
        let state = AppState(Arc::new(Inner {
            store: parts.store,
            config: parts.config,
            cluster: parts.cluster,
            hub: Hub::default(),
            keys,
            clock: parts.clock,
            passwords: Passwords::default(),
            limiter: Limiter::default(),
            mail,
            token_use: TokenUse::default(),
            wake: Wake::default(),
            admission: tokio::sync::Mutex::new(()),
            live: Live::default(),
            seams,
            modules,
            extensions,
            settings: RwLock::new(Arc::new(settings)),
            shutdown,
        }));
        crate::mail::load(&state).await?;
        let generated_setup_token = crate::auth::setup::prepare(&state).await?;
        Ok((
            state,
            Startup {
                generated_setup_token,
            },
        ))
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// The platform settings as they are now.
    pub fn settings(&self) -> Arc<Settings> {
        self.settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replaces the settings this process uses. Store them first.
    pub fn set_settings(&self, settings: Settings) {
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(settings);
    }

    pub fn role_policy(&self, role: Role) -> Policy {
        self.settings().roles.for_role(role).clone()
    }

    /// Whether the optional module `name` (as [`crate::ext::Module::name`] gives it) is mounted.
    pub fn has_module(&self, name: &str) -> bool {
        self.modules.iter().any(|m| m.name() == name)
    }

    /// A user's effective policy: their role's, with their overrides.
    pub fn policy_of(&self, row: &UserRow) -> Policy {
        self.role_policy(row.role).with(&row.overrides)
    }

    /// A user as the API shows them, with their effective policy.
    pub fn user_view(&self, row: &UserRow) -> User {
        row.to_user(&self.role_policy(row.role))
    }

    /// Asks long-lived responses (event streams) and background tasks to finish.
    pub fn begin_shutdown(&self) {
        self.shutdown.send_replace(true);
    }

    /// Changes to `true` when the server is shutting down.
    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Resolves once the server is shutting down.
    pub async fn stopping(rx: &mut watch::Receiver<bool>) {
        let _ = rx.wait_for(|s| *s).await;
    }

    pub fn is_shutting_down(&self) -> bool {
        *self.shutdown.borrow()
    }

    /// Writes recorded token use to the store.
    pub async fn flush_token_use(&self) -> anyhow::Result<()> {
        let uses = self.token_use.take();
        if uses.is_empty() {
            return Ok(());
        }
        if let Err(e) = self.store.record_token_use(&uses).await {
            // Put them back so the next flush tries again.
            for (id, at) in uses {
                self.token_use.record(&id, at);
            }
            return Err(e.into());
        }
        Ok(())
    }
}

/// When tokens were last used, kept in memory and written in batches so that using a token does
/// not cost a database write per request.
#[derive(Debug, Default)]
pub struct TokenUse {
    pending: Mutex<HashMap<String, DateTime<Utc>>>,
}

impl TokenUse {
    pub fn record(&self, token_id: &str, at: DateTime<Utc>) {
        let mut m = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let e = m.entry(token_id.to_string()).or_insert(at);
        if *e < at {
            *e = at;
        }
    }

    /// A use not written yet, so listings can show it.
    pub fn get(&self, token_id: &str) -> Option<DateTime<Utc>> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(token_id)
            .copied()
    }

    pub fn forget(&self, token_id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(token_id);
    }

    pub fn take(&self) -> Vec<(String, DateTime<Utc>)> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .collect()
    }
}
