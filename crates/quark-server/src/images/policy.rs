//! Registry access and workload pins. No password hashing or cached permissions.
use crate::{AppState, audit::Actor, auth::secrets, seams::PullCredential, state::Inner};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http::Method;
use quark_model::{Role, Scope};
use quark_registry::{Authenticator, Credentials, Error, Identity, Policy, Result};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use tokio::sync::OnceCell;

const NODE: &str = "quark-pull";
const PURPOSE: &str = "registry node pull credential";

pub(super) fn credential(state: &AppState) -> PullCredential {
    PullCredential {
        host: state.config.registry.pull_host.clone(),
        user: NODE.into(),
        password: format!(
            "qp_{}",
            URL_SAFE_NO_PAD.encode(state.keys.sign(PURPOSE, NODE.as_bytes()))
        ),
    }
}

// The state owns the registry. A strong reference here would keep the volume
// locked after shutdown and prevent restarting in the same process.
pub(super) struct Host(pub Weak<Inner>);
impl Host {
    fn state(&self) -> Result<AppState> {
        self.0.upgrade().map(AppState).ok_or(Error::Unavailable)
    }
}

fn unavailable(e: quark_store::StoreError) -> Error {
    tracing::warn!(error=%e,"registry policy lookup failed");
    Error::Unavailable
}

#[async_trait]
impl Authenticator for Host {
    async fn authenticate(&self, c: Credentials) -> Result<Option<Identity>> {
        let state = self.state()?;
        let (name, password) = match c {
            Credentials::Basic { username, password } => (Some(username), password),
            Credentials::Bearer(token) => (None, token),
        };
        if let Some(signature) = password.strip_prefix("qp_") {
            let ok = name.as_deref() == Some(NODE)
                && URL_SAFE_NO_PAD
                    .decode(signature)
                    .is_ok_and(|sig| state.keys.verify(PURPOSE, NODE.as_bytes(), &sig));
            return Ok(ok.then(|| Identity {
                username: NODE.into(),
                admin: false,
                push: false,
                delete: false,
                token_name: None,
            }));
        }
        let Some((token, user)) = state
            .store
            .token_with_user(&secrets::hash(&password))
            .await
            .map_err(unavailable)?
        else {
            return Ok(None);
        };
        if token.is_expired(state.now())
            || !token.scopes.contains(&Scope::Registry)
            || !user.is_active()
            || name.is_some_and(|n| n != user.username)
        {
            return Ok(None);
        }
        state.token_use.record(&token.id, state.now());
        let admin = user.is_admin();
        let push = admin || (user.role == Role::Member && state.policy_of(&user).push_images);
        Ok(Some(Identity {
            username: user.username,
            admin,
            push,
            delete: token.scopes.contains(&Scope::Write) && user.role != Role::Viewer,
            token_name: Some(token.name),
        }))
    }

    async fn changed(&self, id: &Identity, repo: &str, path: &str, method: &Method) {
        let Ok(state) = self.state() else { return };
        let actor = Actor {
            name: id.username.clone(),
            token: id.token_name.clone(),
            ..Default::default()
        };
        let action = if method == Method::DELETE {
            if let Ok(store) = super::storage(&state) {
                store.collect.notify_one();
            }
            "image.delete"
        } else if path
            .rsplit_once('/')
            .is_some_and(|(prefix, _)| prefix.ends_with("/manifests"))
        {
            "image.push"
        } else {
            "image.blob"
        };
        super::changed(
            &state,
            &actor,
            action,
            Some(repo),
            format!("Registry accepted {method} /v2/{path}."),
        )
        .await;
    }
}

// A single operation can ask about thousands of tags. Load the active set
// once for that operation. Destructive callers exclude new submissions.
type Pins = HashMap<String, Vec<(String, String)>>;
tokio::task_local! {static PINS: Arc<OnceCell<Pins>>;}
pub(super) async fn with_pins<F: Future>(operation: F) -> F::Output {
    // Only read the workload store if an authenticated request reaches a
    // policy hook. A rejected DELETE should cost just a credential lookup.
    PINS.scope(Arc::default(), operation).await
}

pub(super) async fn check_dependents(state: &AppState, owner: &str) -> Result<()> {
    let pins = load(state, Some(owner)).await?;
    if let Some(repo) = pins
        .keys()
        .find(|repo| repo.split('/').next() == Some(owner))
    {
        return Err(Error::Rejected {
            status: http::StatusCode::FORBIDDEN,
            code: "DENIED",
            message: format!(
                "Another account still uses {repo}. Wait for its workloads to finish before deleting {owner}."
            ),
        });
    }
    Ok(())
}

async fn load(state: &AppState, excluding: Option<&str>) -> Result<Pins> {
    let mut pins = Pins::new();
    let mut add = |written: &str, pinned: &str| {
        let Some((_, rest)) = pinned.split_once('/') else {
            return;
        };
        let Some((repo, digest)) = rest.rsplit_once('@') else {
            return;
        };
        if super::resolve::local(written)
            || pinned.starts_with(&format!("{}/", state.config.registry.pull_host))
        {
            let tag = if written.contains('@') {
                ""
            } else {
                written.rsplit_once(':').map_or("latest", |(_, t)| t)
            };
            pins.entry(repo.into())
                .or_default()
                .push((tag.into(), digest.into()));
        }
    };
    for j in state.store.unfinished_jobs().await.map_err(unavailable)? {
        if excluding != Some(&j.owner)
            && let Some(written) = j.spec.image
        {
            add(&written, &j.image)
        }
    }
    for s in state.store.tended_services().await.map_err(unavailable)? {
        if excluding != Some(&s.owner) && s.deleted_at.is_none() {
            add(&s.spec.image, &s.image)
        }
    }
    Ok(pins)
}

async fn count(state: &AppState, repo: &str, reference: &str, other: Option<&str>) -> Result<u32> {
    let snapshot = PINS.try_with(Arc::clone).unwrap_or_default();
    let pins = snapshot.get_or_try_init(|| load(state, None)).await?;
    Ok(pins
        .get(repo)
        .into_iter()
        .flatten()
        .filter(|(tag, digest)| tag == reference || digest == reference || other == Some(digest))
        .count() as u32)
}

#[async_trait]
impl Policy for Host {
    async fn quota(&self, owner: &str) -> Result<Option<u64>> {
        let state = self.state()?;
        let user = state
            .store
            .user_by_username(owner)
            .await
            .map_err(unavailable)?;
        Ok(user
            .and_then(|u| state.policy_of(&u).registry_quota)
            .map(|q| q.bytes()))
    }
    async fn in_use(&self, repo: &str, r: &str) -> Result<u32> {
        count(&self.state()?, repo, r, None).await
    }
    async fn tag_usage(&self, repo: &str, tag: &str, digest: &str) -> Result<u32> {
        count(&self.state()?, repo, tag, Some(digest)).await
    }
}
