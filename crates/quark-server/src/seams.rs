//! The seams: every place a later module (the registry, the gateway, the Cloudflare integration,
//! metrics, dashboards, controls) attaches to the core, in one file, so those modules never edit
//! the core's code paths.
//!
//! | Seam | What it is |
//! |---|---|
//! | (a) [`ImageResolver`] | Turns an image a caller wrote into what the cluster pulls, and the credential to pull it with ([`ResolvedImage::pull`], seam h). |
//! | (b) [`running_pods`] | Every running pod with its address, labels and metrics settings. |
//! | (c) [`upstream`] | A service's in-cluster address and state, by id. |
//! | (d) [`act`] | Start, stop, restart or cancel a job or service for a named actor, through the API's own code path. |
//! | (e) [`Seams::on_workload_end`] | A callback for when a job finishes or a service is removed or expires. |
//! | (f) [`routes`], [`Integrations`] | The hostnames services answer on, and the domains a user may publish on. |
//! | (g) [`metrics_token`], [`verify_metrics_token`] | The per-workload credential for pushed metrics. |
//! | (i) [`ManifestPart`] | A module that owns a part of a manifest (`dashboards`, `controls`). |
//!
//! A module registers its implementations in [`crate::ext::Module::register`], which runs once,
//! before the server takes requests. Until something is registered the defaults apply:
//! [`DirectImages`], [`NoIntegrations`], and no manifest parts (a manifest that uses one is refused
//! with `not_configured`).

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use quark_model::{
    ApiError, Applied, Job, Manifest, MetricsSpec, Pipeline, Plan, Service, ServiceState, Violation,
};
use quark_store::{PodKind, Tx, UserRow};

use crate::audit::Actor;
use crate::error::AppError;
use crate::keys::Keys;
use crate::state::AppState;

// ---------------------------------------------------------------------------------------------
// (a) and (h): images and the credentials to pull them
// ---------------------------------------------------------------------------------------------

/// What the cluster pulls for an image a caller wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedImage {
    /// The full reference given to the cluster.
    pub reference: String,
    /// The credential the cluster needs to pull it, if any. When present, the workload's
    /// namespace gets it as an image pull secret and every pod names that secret.
    pub pull: Option<PullCredential>,
}

/// A registry login for pulling images.
#[derive(Clone, PartialEq, Eq)]
pub struct PullCredential {
    pub host: String,
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for PullCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PullCredential")
            .field("host", &self.host)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// Turns an image a caller wrote into what the cluster pulls. The registry module replaces the
/// default with one that understands `<user>/<name>` shorthand for its own repositories.
#[async_trait]
pub trait ImageResolver: Send + Sync {
    /// Resolves `image` for `owner`. Refusals are `ApiError`s the caller sees as written.
    async fn resolve(
        &self,
        state: &AppState,
        owner: &UserRow,
        image: &str,
    ) -> Result<ResolvedImage, ApiError>;

    /// Resolve at submission against the nodes eligible for this workload.
    async fn resolve_for(
        &self,
        state: &AppState,
        owner: &UserRow,
        image: &str,
        _architectures: &[String],
    ) -> Result<ResolvedImage, ApiError> {
        self.resolve(state, owner, image).await
    }

    /// Recover a credential for a persisted reference without moving its pin.
    async fn pull(
        &self,
        state: &AppState,
        owner: &UserRow,
        _written: &str,
        pinned: &str,
    ) -> Result<Option<PullCredential>, ApiError> {
        Ok(self.resolve(state, owner, pinned).await?.pull)
    }
}

/// The resolver until the registry is connected: anything with a registry host, and Docker Hub
/// names, pass through unchanged; `<user>/<name>` where `<user>` is a Quark user is refused,
/// because that shorthand means the platform's own registry.
#[derive(Clone, Copy, Debug, Default)]
pub struct DirectImages;

#[async_trait]
impl ImageResolver for DirectImages {
    async fn resolve(
        &self,
        state: &AppState,
        _owner: &UserRow,
        image: &str,
    ) -> Result<ResolvedImage, ApiError> {
        let passthrough = ResolvedImage {
            reference: image.to_string(),
            pull: None,
        };
        let Some((first, _)) = image.split_once('/') else {
            return Ok(passthrough);
        };
        if has_registry_host(first) {
            return Ok(passthrough);
        }
        // `grafana/grafana` is a Docker Hub organisation; `ada/trainer` is Quark shorthand.
        let is_user = state
            .store
            .user_by_username(first)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "cannot look up an image's owner");
                ApiError::unavailable(
                    "The image could not be checked right now. Try again shortly.",
                )
            })?
            .is_some();
        if is_user {
            return Err(ApiError::not_configured(format!(
                "The image {image} names a repository in Quark's registry, which is not connected yet."
            ))
            .hint("Use a full image reference with a registry host, like registry.example.com/team/image:tag."));
        }
        Ok(passthrough)
    }
}

/// Whether the first path component of an image is a registry host, by Docker's rule: it has a
/// dot or a port, or is `localhost`.
pub fn has_registry_host(first: &str) -> bool {
    first.contains('.') || first.contains(':') || first == "localhost"
}

/// Resolves an image for `owner` through the registered resolver.
pub async fn resolve_image(
    state: &AppState,
    owner: &UserRow,
    image: &str,
) -> Result<ResolvedImage, ApiError> {
    state
        .seams
        .image_resolver()
        .resolve(state, owner, image)
        .await
}

// ---------------------------------------------------------------------------------------------
// (b) running pods
// ---------------------------------------------------------------------------------------------

/// A pod whose container is running, for scrape targets and the gateway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningPod {
    pub workload_id: String,
    pub kind: PodKind,
    /// The owner's username.
    pub owner: String,
    /// The job's or service's name.
    pub name: String,
    pub pipeline: Option<String>,
    pub namespace: String,
    pub pod: String,
    pub node: Option<String>,
    /// The pod's address, once it has one.
    pub address: Option<String>,
    pub labels: BTreeMap<String, String>,
    /// Where the workload serves metrics, if its spec says so.
    pub metrics: Option<MetricsSpec>,
}

/// Every running pod Quark manages, read from the cluster now.
pub async fn running_pods(state: &AppState) -> anyhow::Result<Vec<RunningPod>> {
    crate::work::views::running_pods(state).await
}

// ---------------------------------------------------------------------------------------------
// (c) a service's upstream
// ---------------------------------------------------------------------------------------------

/// Where a service is reached inside the cluster, and whether it is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub service_id: String,
    pub owner: String,
    pub name: String,
    pub state: ServiceState,
    pub ready_replicas: u32,
    /// `host:port` of the service's ClusterIP, like `s-4kz7n2qf8m.quark-ada.svc.cluster.local:8080`.
    pub address: String,
    pub expires_at: Option<DateTime<Utc>>,
}

/// The upstream of service `id`, or `None` if there is no such live service.
pub async fn upstream(state: &AppState, id: &str) -> anyhow::Result<Option<Upstream>> {
    let Some(row) = state.store.service_by_id(id).await? else {
        return Ok(None);
    };
    if row.deleted_at.is_some() {
        return Ok(None);
    }
    Ok(Some(Upstream {
        address: crate::work::views::internal_address(&row),
        service_id: row.id,
        owner: row.owner,
        name: row.spec.name,
        state: row.state,
        ready_replicas: row.ready_replicas,
        expires_at: row.expires_at,
    }))
}

// ---------------------------------------------------------------------------------------------
// (d) actions on workloads
// ---------------------------------------------------------------------------------------------

/// A job or a service, by id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Job(String),
    Service(String),
}

/// What to do to a workload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// A service: run its replicas again. A finished job: submit it again as a new job. An
    /// unfinished job: nothing.
    Start,
    /// A service: take its replicas to zero. A job: cancel it.
    Stop,
    /// A service: replace its replicas one at a time. A job: cancel it if unfinished, then submit
    /// it again as a new job.
    Restart,
    /// A job: cancel it. A service: the same as stop.
    Cancel,
}

/// The workload after an action.
#[derive(Clone, Debug, PartialEq)]
pub enum Acted {
    Job(Box<Job>),
    Service(Box<Service>),
}

/// Does `action` to `target` as `actor`, exactly as the API would, audited under the actor's
/// name. The caller decides whether the actor may: this checks only that the workload exists.
pub async fn act(
    state: &AppState,
    actor: &Actor,
    target: Target,
    action: Action,
) -> Result<Acted, AppError> {
    crate::work::ops::act(state, actor, target, action).await
}

// ---------------------------------------------------------------------------------------------
// (e) when a workload ends
// ---------------------------------------------------------------------------------------------

/// A job reached a finished state, or a service was removed or expired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkloadEnded {
    pub id: String,
    pub kind: PodKind,
    pub owner: String,
    pub name: String,
    pub pipeline: Option<String>,
    /// The final state, like `succeeded` or `expired`.
    pub state: String,
    pub reason: Option<String>,
}

/// A callback for [`Seams::on_workload_end`]. It runs on a controller task: spawn for slow work.
pub type EndCallback = Arc<dyn Fn(&AppState, &WorkloadEnded) + Send + Sync>;

// ---------------------------------------------------------------------------------------------
// (f) exposure: routes and integrations
// ---------------------------------------------------------------------------------------------

/// A domain a user may publish services on, from a ready integration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableDomain {
    pub integration_id: String,
    pub domain: String,
    /// The domain is the platform's, shared by everyone, rather than the user's own.
    pub platform: bool,
}

/// The integrations module's answer to "where may this user publish?".
#[async_trait]
pub trait Integrations: Send + Sync {
    /// Ready integrations `user` may publish through: the platform's and their own.
    async fn domains_for(
        &self,
        state: &AppState,
        user: &UserRow,
    ) -> anyhow::Result<Vec<AvailableDomain>>;
}

/// No integrations: nothing can be published until the Cloudflare module registers.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoIntegrations;

#[async_trait]
impl Integrations for NoIntegrations {
    async fn domains_for(&self, _: &AppState, _: &UserRow) -> anyhow::Result<Vec<AvailableDomain>> {
        Ok(Vec::new())
    }
}

/// One hostname the gateway answers on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub hostname: String,
    /// `service` today; controls add their own.
    pub kind: String,
    pub target_id: String,
    /// The owner's username.
    pub owner: String,
    pub public: bool,
    /// The integration a public route is published through.
    pub integration_id: Option<String>,
    pub dns_record_id: Option<String>,
    /// The address people open.
    pub url: String,
}

/// Every route. The hub announces `{"topic":"routes"}` whenever this changes.
pub async fn routes(state: &AppState) -> anyhow::Result<Vec<Route>> {
    crate::work::exposure::all_routes(state).await
}

/// The topic the hub uses when routes change.
pub const ROUTES_TOPIC: &str = "routes";

// ---------------------------------------------------------------------------------------------
// (g) metrics credentials
// ---------------------------------------------------------------------------------------------

const METRICS_PURPOSE: &str = "workload metrics token";
const METRICS_PREFIX: &str = "qm_";

/// The metrics token of workload `id`: `qm_<id>.<signature>`. Derived from the master key, so
/// nothing is stored and every replica of the server agrees.
pub fn metrics_token(keys: &Keys, workload_id: &str) -> String {
    let sig = keys.sign(METRICS_PURPOSE, workload_id.as_bytes());
    format!(
        "{METRICS_PREFIX}{workload_id}.{}",
        URL_SAFE_NO_PAD.encode(sig)
    )
}

/// The workload id a metrics token was minted for, or `None` if it is not one of ours.
pub fn verify_metrics_token(keys: &Keys, token: &str) -> Option<String> {
    let rest = token.strip_prefix(METRICS_PREFIX)?;
    let (id, sig) = rest.rsplit_once('.')?;
    let sig = URL_SAFE_NO_PAD.decode(sig).ok()?;
    keys.verify(METRICS_PURPOSE, id.as_bytes(), &sig)
        .then(|| id.to_string())
}

// ---------------------------------------------------------------------------------------------
// (i) manifest parts
// ---------------------------------------------------------------------------------------------

/// The parts of a manifest that belong to modules other than the core, by field name.
pub const MANIFEST_PARTS: [&str; 2] = ["dashboards", "controls"];

/// Whether `manifest` has entries in the part called `name`.
pub fn manifest_uses(manifest: &Manifest, name: &str) -> bool {
    match name {
        "dashboards" => !manifest.dashboards.is_empty(),
        "controls" => !manifest.controls.is_empty(),
        _ => false,
    }
}

/// What a manifest part sees during one apply.
#[derive(Clone, Copy, Debug)]
pub struct ApplyContext<'a> {
    pub owner: &'a UserRow,
    pub manifest: &'a Manifest,
    pub pipeline: Option<&'a str>,
    /// The ids this apply gives its jobs, by name.
    pub jobs: &'a BTreeMap<String, String>,
    /// The ids this apply gives its services, by name.
    pub services: &'a BTreeMap<String, String>,
    pub dry_run: bool,
    pub now: DateTime<Utc>,
}

/// A module that owns one part of a manifest. The apply calls, in order: [`check`](Self::check)
/// (with every other check, before anything is written), [`plan`](Self::plan), then, unless it
/// is a dry run, [`create`](Self::create) inside the apply's transaction and
/// [`after_commit`](Self::after_commit) once it has committed. Pipelines call
/// [`list`](Self::list) and [`remove`](Self::remove).
#[async_trait]
pub trait ManifestPart: Send + Sync {
    /// The manifest field this part owns: one of [`MANIFEST_PARTS`].
    fn name(&self) -> &'static str;

    /// Problems with this part's entries, as violations with field paths like
    /// `dashboards[0].target`. Names in the manifest resolve through `cx.jobs` and `cx.services`.
    ///
    /// A violation whose code starts with `policy_` (like `policy_dashboards_not_allowed`) is a
    /// policy refusal and answers `policy_denied`; any other code is a spec problem and answers
    /// `validation_failed`. Either way nothing in the manifest is created.
    async fn check(
        &self,
        state: &AppState,
        cx: &ApplyContext<'_>,
    ) -> anyhow::Result<Vec<Violation>>;

    /// Adds warnings about this part to the plan. Most parts cost nothing and add nothing.
    fn plan(&self, _cx: &ApplyContext<'_>, _plan: &mut Plan) {}

    /// Writes this part's entries in the apply's transaction and adds them to `applied`.
    async fn create(
        &self,
        state: &AppState,
        cx: &ApplyContext<'_>,
        tx: &mut Tx,
        applied: &mut Applied,
    ) -> Result<(), AppError>;

    /// Runs once the apply has committed, for work outside the database. Failures are the
    /// module's to log and retry.
    async fn after_commit(&self, _state: &AppState, _applied: &Applied) {}

    /// Adds what `pipeline` of `owner` holds of this part.
    async fn list(
        &self,
        state: &AppState,
        owner: &UserRow,
        pipeline: &str,
        into: &mut Pipeline,
    ) -> anyhow::Result<()>;

    /// Removes this part's entries of `pipeline`, in the caller's transaction.
    async fn remove(
        &self,
        state: &AppState,
        owner: &UserRow,
        pipeline: &str,
        tx: &mut Tx,
    ) -> anyhow::Result<()>;
}

// ---------------------------------------------------------------------------------------------
// The registry of seams
// ---------------------------------------------------------------------------------------------

/// What modules have registered. Lives on [`AppState`] as `state.seams`.
#[derive(Default)]
pub struct Seams {
    images: RwLock<Option<Arc<dyn ImageResolver>>>,
    integrations: RwLock<Option<Arc<dyn Integrations>>>,
    parts: RwLock<Vec<Arc<dyn ManifestPart>>>,
    ended: RwLock<Vec<EndCallback>>,
}

impl Seams {
    /// Replaces the image resolver. The registry module calls this.
    pub fn set_image_resolver(&self, resolver: Arc<dyn ImageResolver>) {
        *self.images.write().unwrap_or_else(|e| e.into_inner()) = Some(resolver);
    }

    /// The resolver in use.
    pub fn image_resolver(&self) -> Arc<dyn ImageResolver> {
        self.images
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| Arc::new(DirectImages))
    }

    /// Replaces the integrations source. The Cloudflare module calls this.
    pub fn set_integrations(&self, integrations: Arc<dyn Integrations>) {
        *self.integrations.write().unwrap_or_else(|e| e.into_inner()) = Some(integrations);
    }

    /// The integrations source in use.
    pub fn integrations(&self) -> Arc<dyn Integrations> {
        self.integrations
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| Arc::new(NoIntegrations))
    }

    /// Registers the owner of one manifest part. A second registration of the same name
    /// replaces the first.
    pub fn register_manifest_part(&self, part: Arc<dyn ManifestPart>) {
        let mut parts = self.parts.write().unwrap_or_else(|e| e.into_inner());
        parts.retain(|p| p.name() != part.name());
        parts.push(part);
    }

    /// Every registered manifest part.
    pub fn manifest_parts(&self) -> Vec<Arc<dyn ManifestPart>> {
        self.parts.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The part called `name`, if a module registered it.
    pub fn manifest_part(&self, name: &str) -> Option<Arc<dyn ManifestPart>> {
        self.manifest_parts().into_iter().find(|p| p.name() == name)
    }

    /// Calls `callback` every time a workload ends.
    pub fn on_workload_end(&self, callback: EndCallback) {
        self.ended
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(callback);
    }

    /// Tells every registered callback that a workload ended.
    pub(crate) fn workload_ended(&self, state: &AppState, ended: &WorkloadEnded) {
        let callbacks = self.ended.read().unwrap_or_else(|e| e.into_inner()).clone();
        for c in callbacks {
            c(state, ended);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_tokens_round_trip_and_reject_tampering() {
        let keys = Keys::new([7; 32]);
        let token = metrics_token(&keys, "j-4kz7n2qf8m");
        assert!(token.starts_with("qm_j-4kz7n2qf8m."));
        assert_eq!(
            verify_metrics_token(&keys, &token).as_deref(),
            Some("j-4kz7n2qf8m")
        );
        let forged = token.replace("j-4kz7n2qf8m", "j-aaaaaaaaaa");
        assert_eq!(verify_metrics_token(&keys, &forged), None);
        assert_eq!(verify_metrics_token(&Keys::new([8; 32]), &token), None);
        assert_eq!(verify_metrics_token(&keys, "qm_nodot"), None);
        assert_eq!(verify_metrics_token(&keys, "bearer"), None);
    }

    #[test]
    fn registry_hosts_follow_dockers_rule() {
        assert!(has_registry_host("registry.example.com"));
        assert!(has_registry_host("localhost"));
        assert!(has_registry_host("registry:5000"));
        assert!(!has_registry_host("ada"));
        assert!(!has_registry_host("library"));
    }
}
