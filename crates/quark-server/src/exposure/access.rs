//! The gateway's view of Quark: who someone is, the owners' secrets, and what a control page
//! shows and does. These ask the store; the gateway caches their answers for a few seconds.

use std::time::Duration;

use async_trait::async_trait;
use bytes::BytesMut;
use futures::StreamExt;
use quark_gateway::{
    Actor, ControlTarget, Controls, Identity, LookupError, Pressed, Route, SecretValue, Secrets,
    TargetState,
};
use quark_model::{Access, ControlAction, Role, UserStatus, ids};
use quark_store::{ControlRow, UserRow};

use crate::audit;
use crate::seams::{self, Action, Target};
use crate::state::AppState;
use crate::work::{SECRET_PURPOSE, logs};

fn unavailable(what: &str, e: impl std::fmt::Display) -> LookupError {
    tracing::warn!(error = %e, "the gateway cannot read {what}");
    LookupError::new(format!("Quark cannot read {what} right now."))
}

async fn active_user(state: &AppState, username: &str) -> Result<Option<UserRow>, LookupError> {
    let user = state
        .store
        .user_by_username(username)
        .await
        .map_err(|e| unavailable("its users", e))?;
    Ok(user.filter(|u| u.status == UserStatus::Active))
}

/// Owners' secrets, for password access.
pub struct StoreSecrets(pub AppState);

#[async_trait]
impl Secrets for StoreSecrets {
    async fn secret(&self, owner: &str, name: &str) -> Result<Option<SecretValue>, LookupError> {
        let state = &self.0;
        let Some(user) = active_user(state, owner).await? else {
            return Ok(None);
        };
        let Some(sealed) = state
            .store
            .sealed_secret(&user.id, name)
            .await
            .map_err(|e| unavailable("secrets", e))?
        else {
            return Ok(None);
        };
        let value = state
            .keys
            .open(SECRET_PURPOSE, &sealed)
            .map_err(|e| unavailable("a secret", e))?;
        Ok(Some(SecretValue::new(value)))
    }
}

/// Sessions and tokens to users, and access lists.
pub struct StoreIdentity(pub AppState);

#[async_trait]
impl Identity for StoreIdentity {
    async fn user_for_token(&self, token: &str) -> Result<Option<String>, LookupError> {
        let state = &self.0;
        let hash = crate::auth::secrets::hash(token);
        let Some((row, user)) = state
            .store
            .token_with_user(&hash)
            .await
            .map_err(|e| unavailable("tokens", e))?
        else {
            return Ok(None);
        };
        let live = row.expires_at.is_none_or(|t| t > state.now());
        Ok((live && user.status == UserStatus::Active).then_some(user.username))
    }

    async fn may_use(&self, username: &str, route: &Route) -> Result<bool, LookupError> {
        let Some(user) = active_user(&self.0, username).await? else {
            return Ok(false);
        };
        if user.username == route.owner || user.role == Role::Admin {
            return Ok(true);
        }
        Ok(match &route.access {
            // An empty list shares with nobody: the owner and admins only.
            Access::Quark { users } => users.iter().any(|u| *u == username),
            // Someone signed in to Quark may always use a password or open route as well.
            Access::Password { .. } | Access::Open => true,
        })
    }
}

/// Control pages: their targets, their buttons and their logs.
pub struct StoreControls(pub AppState);

/// How long a log tail may take before the page shows what it has.
const LOG_WAIT: Duration = Duration::from_secs(5);
/// The most a log tail shows.
const LOG_LIMIT: usize = 64 * 1024;

impl StoreControls {
    async fn control(&self, id: &str) -> Result<ControlRow, LookupError> {
        self.0
            .store
            .control(id)
            .await
            .map_err(|e| unavailable("controls", e))?
            .ok_or_else(|| LookupError::new("This control no longer exists."))
    }

    fn target_of(control: &ControlRow, target_id: &str) -> Result<Target, LookupError> {
        if control.spec.jobs.iter().any(|j| j == target_id) {
            Ok(Target::Job(target_id.to_string()))
        } else if control.spec.services.iter().any(|s| s == target_id) {
            Ok(Target::Service(target_id.to_string()))
        } else {
            Err(LookupError::new(
                "That is not one of this control's jobs or services.",
            ))
        }
    }

    /// The target and the control's owner, checked again on every use: the owner must still be
    /// active, and the target still theirs, or anyone's while the owner is an admin (an admin
    /// may make a control over another user's service, as the API allows at creation).
    async fn owned_target(
        &self,
        control: &ControlRow,
        target_id: &str,
    ) -> Result<(Target, UserRow), LookupError> {
        let target = Self::target_of(control, target_id)?;
        let store = &self.0.store;
        let owner = store
            .user_by_id(&control.user_id)
            .await
            .map_err(|e| unavailable("its users", e))?
            .filter(|u| u.status == UserStatus::Active)
            .ok_or_else(|| {
                LookupError::new("The owner of this control cannot act on anything right now.")
            })?;
        let target_owner = match &target {
            Target::Job(id) => store
                .job_by_id(id)
                .await
                .map_err(|e| unavailable("jobs", e))?
                .map(|j| j.user_id),
            Target::Service(id) => store
                .service_by_id(id)
                .await
                .map_err(|e| unavailable("services", e))?
                .filter(|s| s.deleted_at.is_none())
                .map(|s| s.user_id),
        };
        match target_owner {
            Some(o) if o == owner.id || owner.role == Role::Admin => Ok((target, owner)),
            Some(_) => Err(LookupError::new(
                "That job or service no longer belongs to this control's owner.",
            )),
            None => Err(LookupError::new("That job or service no longer exists.")),
        }
    }
}

#[async_trait]
impl Controls for StoreControls {
    async fn targets(&self, control_id: &str) -> Result<Vec<ControlTarget>, LookupError> {
        let control = self.control(control_id).await?;
        let store = &self.0.store;
        let mut out = Vec::new();
        for id in &control.spec.jobs {
            let Some(j) = store
                .job_by_id(id)
                .await
                .map_err(|e| unavailable("jobs", e))?
            else {
                continue;
            };
            let detail = match j.exit_code {
                Some(code) => Some(format!("exit code {code}")),
                None if !j.message.is_empty() => Some(j.message.clone()),
                None => None,
            };
            out.push(ControlTarget {
                id: j.id,
                name: j.spec.name,
                state: TargetState::Job(j.state),
                detail,
            });
        }
        for id in &control.spec.services {
            let Some(s) = store
                .service_by_id(id)
                .await
                .map_err(|e| unavailable("services", e))?
                .filter(|s| s.deleted_at.is_none())
            else {
                continue;
            };
            let detail = format!("{} of {} replicas ready", s.ready_replicas, s.spec.replicas);
            out.push(ControlTarget {
                id: s.id,
                name: s.spec.name,
                state: TargetState::Service(s.state),
                detail: Some(detail),
            });
        }
        Ok(out)
    }

    async fn perform(
        &self,
        control_id: &str,
        target_id: &str,
        action: ControlAction,
        actor: &Actor,
    ) -> Result<Pressed, LookupError> {
        let state = &self.0;
        let control = self.control(control_id).await?;
        let (target, owner) = self.owned_target(&control, target_id).await?;
        let (act, verb) = match action {
            ControlAction::Start => (Action::Start, "Starting"),
            ControlAction::Stop => (Action::Stop, "Stopping"),
            ControlAction::Restart => (Action::Restart, "Restarting"),
            ControlAction::Logs => {
                return Err(LookupError::new(
                    "Logs are shown on the page; there is nothing to do.",
                ));
            }
        };
        // The action is the owner's, done through this control: the audit log says so, and who
        // pressed the button.
        let pressed_by = match &actor.user {
            Some(u) => format!("{} as {u}", actor.via.as_str()),
            None => actor.via.as_str().to_string(),
        };
        let as_owner = audit::Actor {
            name: owner.username.clone(),
            token: Some(format!("control {}", control.spec.name)),
            agent: Some(format!("gateway ({pressed_by})")),
            ip: Some(actor.client_ip.to_string()),
        };
        match seams::act(state, &as_owner, target, act).await {
            Ok(acted) => {
                // A job that was over runs again as a new job, and that is the one acted on.
                let (name, target) = match acted {
                    seams::Acted::Job(j) => (j.spec.name.clone(), j.id.clone()),
                    seams::Acted::Service(s) => (s.spec.name.clone(), s.id.clone()),
                };
                Ok(Pressed {
                    message: format!("{verb} {name}."),
                    target,
                })
            }
            Err(e) => Err(LookupError::new(e.api().message.clone())),
        }
    }

    async fn log_tail(
        &self,
        control_id: &str,
        target_id: &str,
        lines: usize,
    ) -> Result<String, LookupError> {
        let state = &self.0;
        let control = self.control(control_id).await?;
        let (target, _) = self.owned_target(&control, target_id).await?;
        let tail = u32::try_from(lines).unwrap_or(u32::MAX);
        let sources = match target {
            Target::Job(id) => {
                let Some(job) = state
                    .store
                    .job_by_id(&id)
                    .await
                    .map_err(|e| unavailable("jobs", e))?
                else {
                    return Ok(String::new());
                };
                if job.attempt == 0 {
                    return Ok(String::new());
                }
                let ns = ids::user_namespace(&job.owner);
                (0..job.spec.workers)
                    .map(|w| logs::Source {
                        workload: job.id.clone(),
                        namespace: ns.clone(),
                        pod: format!("{}-{}-{w}", job.id, job.attempt),
                        prefix: (job.spec.workers > 1).then(|| format!("[w{w}] ")),
                    })
                    .collect::<Vec<_>>()
            }
            Target::Service(id) => {
                let pods = state
                    .store
                    .pods_of(&id)
                    .await
                    .map_err(|e| unavailable("pods", e))?;
                let many = pods.len() > 1;
                pods.into_iter()
                    .map(|p| logs::Source {
                        workload: id.clone(),
                        prefix: many.then(|| format!("[r{}] ", p.index)),
                        namespace: p.namespace,
                        pod: p.name,
                    })
                    .collect()
            }
        };
        let mut stream = logs::read(
            state,
            sources,
            logs::Reading {
                tail: Some(tail),
                ..logs::Reading::default()
            },
        )
        .await;
        let mut out = BytesMut::new();
        let collect = async {
            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(b) => out.extend_from_slice(&b),
                    Err(e) => {
                        // What the cluster said is for the server's log, not for whoever the
                        // page is shared with.
                        tracing::warn!(control = control_id, target = target_id, error = %e, "a control page's log could not be read to its end");
                        out.extend_from_slice(b"[quark] The log could not be read to its end.\n");
                        break;
                    }
                }
                if out.len() > LOG_LIMIT {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(LOG_WAIT, collect).await;
        let text = String::from_utf8_lossy(&out).into_owned();
        // Several pods' lines arrive interleaved; keep the last `lines` of them all.
        let all: Vec<&str> = text.lines().collect();
        let skip = all.len().saturating_sub(lines);
        Ok(all[skip..].join("\n"))
    }
}
