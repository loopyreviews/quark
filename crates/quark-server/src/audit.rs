//! Recording writes in the audit log: who (the user, the token's name, the agent header, the
//! address), what, to what, and how it went. Never a secret and never a request body.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use quark_model::AuditOutcome;
use quark_store::NewAuditEvent;

use crate::middleware::RequestCtx;
use crate::state::AppState;

/// The header a coding agent sends to say it made the request. Attribution only.
pub const AGENT_HEADER: &str = "x-quark-agent";

/// Who did something.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actor {
    /// A username, `anonymous` or `system`.
    pub name: String,
    pub token: Option<String>,
    pub agent: Option<String>,
    pub ip: Option<String>,
}

impl Actor {
    /// The platform acting on its own.
    pub fn system() -> Actor {
        Actor {
            name: "system".into(),
            ..Actor::default()
        }
    }

    /// The same caller, now known to be `username`.
    #[must_use]
    pub fn as_user(&self, username: &str) -> Actor {
        Actor {
            name: username.into(),
            ..self.clone()
        }
    }
}

/// Who is calling before they are signed in: their address and agent header. Never fails.
#[derive(Clone, Debug)]
pub struct Caller {
    pub ip: Option<String>,
    pub agent: Option<String>,
    pub user_agent: Option<String>,
}

impl Caller {
    pub fn actor(&self) -> Actor {
        Actor {
            name: "anonymous".into(),
            token: None,
            agent: self.agent.clone(),
            ip: self.ip.clone(),
        }
    }

    pub fn from_parts(parts: &Parts) -> Caller {
        let ip = parts
            .extensions
            .get::<Arc<RequestCtx>>()
            .and_then(|c| c.ip.clone());
        let agent = parts
            .headers
            .get(AGENT_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(clean_agent);
        let user_agent = parts
            .headers
            .get(axum::http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.chars().take(200).collect());
        Caller {
            ip,
            agent,
            user_agent,
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Caller::from_parts(parts))
    }
}

/// The agent header, kept when it is a short plain name.
fn clean_agent(v: &str) -> Option<String> {
    let v = v.trim();
    let ok = !v.is_empty() && v.len() <= 64 && v.bytes().all(|b| b.is_ascii_graphic() || b == b' ');
    ok.then(|| v.to_string())
}

impl AppState {
    /// Appends an audit entry. A failure to write it is logged, not returned: by the time it is
    /// written the action has happened, and the caller must learn that.
    ///
    /// It writes through the store's one writer connection, so never call it while holding a
    /// transaction: commit or roll back first, or the two wait on each other.
    pub async fn audit(
        &self,
        actor: &Actor,
        action: &str,
        target: Option<&str>,
        outcome: AuditOutcome,
        summary: impl Into<String>,
    ) {
        let event = NewAuditEvent {
            at: self.now(),
            actor: actor.name.clone(),
            token: actor.token.clone(),
            agent: actor.agent.clone(),
            action: action.into(),
            target: target.map(Into::into),
            outcome,
            summary: summary.into(),
            ip: actor.ip.clone(),
        };
        if let Err(e) = self.store.append_audit(&event).await {
            tracing::error!(error = %e, action, "cannot write an audit entry");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_short_plain_names() {
        assert_eq!(clean_agent(" claude-code ").as_deref(), Some("claude-code"));
        assert_eq!(clean_agent("codex 1.2").as_deref(), Some("codex 1.2"));
        assert_eq!(clean_agent(""), None);
        assert_eq!(clean_agent("a\u{7}b"), None);
        assert_eq!(clean_agent(&"x".repeat(65)), None);
    }
}
