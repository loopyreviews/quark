//! In-memory implementations of the gateway's traits, for tests and for running the gateway
//! without a store.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, RwLock};

use async_trait::async_trait;
use quark_model::service::{Access, ControlAction};

use crate::traits::{
    Actor, ControlTarget, Controls, Identity, LookupError, Pressed, Route, Routes, SecretValue,
    Secrets, TargetState,
};

fn read<T>(l: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(l: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

/// Routes by hostname.
#[derive(Debug, Default)]
pub struct MemoryRoutes {
    routes: RwLock<HashMap<String, Route>>,
    failing: RwLock<bool>,
}

impl MemoryRoutes {
    pub fn new() -> MemoryRoutes {
        MemoryRoutes::default()
    }

    /// Adds or replaces the route for a hostname.
    pub fn insert(&self, host: impl Into<String>, route: Route) {
        write(&self.routes).insert(host.into().to_ascii_lowercase(), route);
    }

    pub fn remove(&self, host: &str) {
        write(&self.routes).remove(host);
    }

    /// Changes the route for a hostname in place.
    pub fn update(&self, host: &str, f: impl FnOnce(&mut Route)) {
        if let Some(r) = write(&self.routes).get_mut(host) {
            f(r);
        }
    }

    /// Makes every lookup fail, like a store that is down.
    pub fn set_failing(&self, failing: bool) {
        *write(&self.failing) = failing;
    }
}

#[async_trait]
impl Routes for MemoryRoutes {
    async fn resolve(&self, host: &str) -> Result<Option<Route>, LookupError> {
        if *read(&self.failing) {
            return Err(LookupError::new("the route store is unavailable"));
        }
        Ok(read(&self.routes).get(host).cloned())
    }
}

/// Secrets by owner and name.
#[derive(Debug, Default)]
pub struct MemorySecrets {
    secrets: RwLock<HashMap<(String, String), SecretValue>>,
}

impl MemorySecrets {
    pub fn new() -> MemorySecrets {
        MemorySecrets::default()
    }

    pub fn set(&self, owner: &str, name: &str, value: impl Into<Vec<u8>>) {
        write(&self.secrets).insert((owner.into(), name.into()), SecretValue::new(value));
    }

    pub fn remove(&self, owner: &str, name: &str) {
        write(&self.secrets).remove(&(owner.into(), name.into()));
    }
}

#[async_trait]
impl Secrets for MemorySecrets {
    async fn secret(&self, owner: &str, name: &str) -> Result<Option<SecretValue>, LookupError> {
        Ok(read(&self.secrets)
            .get(&(owner.to_string(), name.to_string()))
            .cloned())
    }
}

/// Users, admins and API tokens, deciding access the way the server does: the owner, admins,
/// listed users. An empty list shares with nobody else.
#[derive(Debug, Default)]
pub struct MemoryIdentity {
    users: RwLock<HashSet<String>>,
    admins: RwLock<HashSet<String>>,
    tokens: RwLock<HashMap<String, String>>,
}

impl MemoryIdentity {
    pub fn new() -> MemoryIdentity {
        MemoryIdentity::default()
    }

    /// Adds an active user.
    pub fn add_user(&self, username: &str) {
        write(&self.users).insert(username.into());
    }

    /// Disables a user: they no longer get in anywhere.
    pub fn disable_user(&self, username: &str) {
        write(&self.users).remove(username);
    }

    pub fn add_admin(&self, username: &str) {
        self.add_user(username);
        write(&self.admins).insert(username.into());
    }

    /// Gives a user an API token.
    pub fn add_token(&self, token: &str, username: &str) {
        write(&self.tokens).insert(token.into(), username.into());
    }
}

#[async_trait]
impl Identity for MemoryIdentity {
    async fn user_for_token(&self, token: &str) -> Result<Option<String>, LookupError> {
        let user = read(&self.tokens).get(token).cloned();
        Ok(user.filter(|u| read(&self.users).contains(u)))
    }

    async fn may_use(&self, username: &str, route: &Route) -> Result<bool, LookupError> {
        if !read(&self.users).contains(username) {
            return Ok(false);
        }
        if username == route.owner || read(&self.admins).contains(username) {
            return Ok(true);
        }
        Ok(match &route.access {
            Access::Quark { users } => users.iter().any(|u| u == username),
            Access::Password { .. } | Access::Open => true,
        })
    }
}

/// One press of a control's button, as recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Performed {
    pub control_id: String,
    pub target_id: String,
    pub action: ControlAction,
    pub actor: Actor,
}

/// Control targets whose state changes when buttons are pressed, the way the server's would.
#[derive(Debug, Default)]
pub struct MemoryControls {
    targets: RwLock<HashMap<String, Vec<ControlTarget>>>,
    logs: RwLock<HashMap<String, String>>,
    performed: Mutex<Vec<Performed>>,
    refuse: RwLock<Option<String>>,
}

impl MemoryControls {
    pub fn new() -> MemoryControls {
        MemoryControls::default()
    }

    pub fn set_targets(&self, control_id: &str, targets: Vec<ControlTarget>) {
        write(&self.targets).insert(control_id.into(), targets);
    }

    pub fn set_log(&self, target_id: &str, text: &str) {
        write(&self.logs).insert(target_id.into(), text.into());
    }

    /// Makes every action fail with this sentence.
    pub fn refuse_with(&self, message: Option<&str>) {
        *write(&self.refuse) = message.map(str::to_string);
    }

    /// Every button press so far.
    pub fn performed(&self) -> Vec<Performed> {
        self.performed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[async_trait]
impl Controls for MemoryControls {
    async fn targets(&self, control_id: &str) -> Result<Vec<ControlTarget>, LookupError> {
        Ok(read(&self.targets)
            .get(control_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn perform(
        &self,
        control_id: &str,
        target_id: &str,
        action: ControlAction,
        actor: &Actor,
    ) -> Result<Pressed, LookupError> {
        if let Some(m) = read(&self.refuse).clone() {
            return Err(LookupError::new(m));
        }
        self.performed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Performed {
                control_id: control_id.into(),
                target_id: target_id.into(),
                action,
                actor: actor.clone(),
            });
        use quark_model::job::JobState;
        use quark_model::service::ServiceState;
        let mut all = write(&self.targets);
        let Some(t) = all
            .get_mut(control_id)
            .and_then(|ts| ts.iter_mut().find(|t| t.id == target_id))
        else {
            return Err(LookupError::new("that is no longer part of this control"));
        };
        // As on the server, a job that is over runs again as a new job, which takes its place.
        let again = match (t.state, action) {
            (TargetState::Job(s), ControlAction::Start) => s.is_terminal(),
            (TargetState::Job(_), ControlAction::Restart) => true,
            _ => false,
        };
        if again {
            t.id = format!("{}-again", t.id);
        }
        t.state = match (t.state, action) {
            (TargetState::Service(_), ControlAction::Start | ControlAction::Restart) => {
                TargetState::Service(ServiceState::Deploying)
            }
            (TargetState::Service(_), ControlAction::Stop) => {
                TargetState::Service(ServiceState::Stopped)
            }
            (TargetState::Job(_), ControlAction::Start | ControlAction::Restart) => {
                TargetState::Job(JobState::Queued)
            }
            (TargetState::Job(_), ControlAction::Stop) => TargetState::Job(JobState::Cancelled),
            (s, _) => s,
        };
        let verb = match action {
            ControlAction::Start => "Starting",
            ControlAction::Stop => "Stopping",
            ControlAction::Restart => "Restarting",
            ControlAction::Logs => "Showing",
        };
        Ok(Pressed {
            message: format!("{verb} {}.", t.name),
            target: t.id.clone(),
        })
    }

    async fn log_tail(
        &self,
        _control_id: &str,
        target_id: &str,
        lines: usize,
    ) -> Result<String, LookupError> {
        let text = read(&self.logs).get(target_id).cloned().unwrap_or_default();
        let all: Vec<&str> = text.lines().collect();
        let start = all.len().saturating_sub(lines);
        Ok(all[start..].join("\n"))
    }
}
