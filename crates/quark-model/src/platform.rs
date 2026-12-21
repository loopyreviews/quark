//! The rest of the platform's objects: images, dashboards, secrets, volumes, integrations, the
//! audit log, manifests and change events.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Violation;
use crate::cu::Cu;
use crate::ids::validate_name;
use crate::job::{Estimate, Job, JobSpec};
use crate::resources::{DurationSecs, Memory};
use crate::service::{Control, ControlSpec, Service, ServiceSpec, ServiceUrl};

// ---------------------------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------------------------

/// A repository in Quark's registry. Its name is `<owner>/<repo>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    pub name: String,
    pub owner: String,
    /// The owner's profile picture, when they have one. See `User::avatar_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_avatar_url: Option<String>,
    pub tags: u32,
    /// Bytes of the layers its tags reference. Layers shared between tags are counted once.
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pulled_at: Option<DateTime<Utc>>,
    /// The rule that prunes its tags. `null` uses the platform default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<Retention>,
}

/// One tag of a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageTag {
    pub repository: String,
    pub tag: String,
    pub digest: String,
    pub size_bytes: u64,
    /// Like `linux/arm64`. More than one for a multi-platform image.
    pub platforms: Vec<String>,
    pub pushed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pulled_at: Option<DateTime<Utc>>,
    /// What to write in a spec's `image` to run this tag: `<owner>/<repo>:<tag>`.
    pub reference: String,
    /// Workloads that are queued or running with this tag. A tag in use is never pruned.
    pub in_use: u32,
}

/// Which tags of a repository to keep. A tag is kept if any rule keeps it; untagged images are
/// removed after `untagged_after`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    /// Keep the most recently pushed tags, this many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_last: Option<u32>,
    /// Keep tags pushed or pulled within this long.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_within: Option<DurationSecs>,
    /// Always keep tags matching these patterns. `*` matches any run of characters.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep_tags: Vec<String>,
    /// Remove images no tag points to after this long.
    #[serde(default = "default_untagged_after")]
    pub untagged_after: DurationSecs,
}

fn default_untagged_after() -> DurationSecs {
    DurationSecs::from_hours(24)
}

impl Default for Retention {
    fn default() -> Self {
        Retention {
            keep_last: Some(10),
            keep_within: Some(DurationSecs(14 * 86_400)),
            keep_tags: vec!["latest".into()],
            untagged_after: default_untagged_after(),
        }
    }
}

/// Registry storage in total.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryUsage {
    pub repositories: u32,
    pub tags: u32,
    /// Bytes on disk, counting each layer once.
    pub stored_bytes: u64,
    /// Bytes the volume has left. `null` when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_gc: Option<GcReport>,
}

/// What one garbage collection did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GcReport {
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub tags_removed: u32,
    pub manifests_removed: u32,
    pub blobs_removed: u32,
    pub bytes_freed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Secrets and volumes
// ---------------------------------------------------------------------------------------------

/// A secret, without its value. Values are write-only: they are set, used by workloads, and never read back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub name: String,
    pub owner: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Ids of jobs, services and controls that use it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_by: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSecret {
    pub value: String,
}

impl std::fmt::Debug for SetSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SetSecret { value: <redacted> }")
    }
}

/// The largest secret value accepted, in bytes.
pub const SECRET_MAX_BYTES: usize = 64 * 1024;

/// A named volume of a user's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub name: String,
    pub owner: String,
    pub size: Memory,
    /// The node its data lives on, once it has been used. Work that mounts it runs there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Ids of unfinished jobs and services that mount it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_by: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// Dashboards and metrics
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    #[default]
    Timeseries,
    Stat,
    Gauge,
    Bar,
    Table,
}

/// One chart of a dashboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub title: String,
    /// A PromQL query. `$job`, `$service` and `$pipeline` are replaced by the dashboard's target.
    pub query: String,
    #[serde(default)]
    pub kind: ChartKind,
    /// A Grafana unit id like `percentunit`, `bytes`, `s` or `short`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// A legend template like `{{worker}}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<String>,
    /// Columns out of 24. Defaults to 12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u8>,
}

/// What a dashboard is about. Its queries' `$job`, `$service` and `$pipeline` come from here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DashboardTarget {
    /// A job id, or in a manifest the name of a job in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
}

impl DashboardTarget {
    pub fn is_empty(&self) -> bool {
        self.job.is_none() && self.service.is_none() && self.pipeline.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DashboardSpec {
    /// Unique among the owner's dashboards.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "DashboardTarget::is_empty")]
    pub target: DashboardTarget,
    pub charts: Vec<Chart>,
}

impl DashboardSpec {
    pub fn validate(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        if let Err(e) = validate_name("dashboard name", &self.name) {
            out.push(Violation::new("name", "invalid_name", e.to_string()));
        }
        if self.charts.is_empty() {
            out.push(Violation::new(
                "charts",
                "no_charts",
                "A dashboard needs at least one chart.",
            ));
        }
        if self.charts.len() > 48 {
            out.push(Violation::new(
                "charts",
                "too_many_charts",
                "A dashboard holds at most 48 charts.",
            ));
        }
        for (i, c) in self.charts.iter().enumerate() {
            if c.title.trim().is_empty() {
                out.push(Violation::new(
                    format!("charts[{i}].title"),
                    "title_required",
                    "Every chart needs a title.",
                ));
            }
            if c.query.trim().is_empty() {
                out.push(Violation::new(
                    format!("charts[{i}].query"),
                    "query_required",
                    "Every chart needs a PromQL query.",
                ));
            }
            if let Some(w) = c.width
                && !(1..=24).contains(&w)
            {
                out.push(Violation::new(
                    format!("charts[{i}].width"),
                    "invalid_width",
                    "width is a number of columns from 1 to 24.",
                ));
            }
        }
        out
    }
}

/// A dashboard as the API returns it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dashboard {
    pub id: String,
    /// `platform` for the built-in ones.
    pub owner: String,
    pub spec: DashboardSpec,
    /// Shipped with Quark; cannot be edited or deleted.
    pub builtin: bool,
    /// The page in the Quark dashboard that shows it.
    pub url: String,
    /// The path of the embedded Grafana view, relative to the base URL. Empty when Grafana is off.
    pub embed_path: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A PromQL query. With `start` and `end` it is a range query, otherwise an instant one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricQuery {
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<DateTime<Utc>>,
    /// Seconds between points of a range query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<DurationSecs>,
}

/// One series of a query result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetricSeries {
    pub labels: std::collections::BTreeMap<String, String>,
    /// Pairs of Unix seconds and value.
    pub points: Vec<(f64, f64)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetricResult {
    pub series: Vec<MetricSeries>,
}

// ---------------------------------------------------------------------------------------------
// Integrations
// ---------------------------------------------------------------------------------------------

/// Whose integration it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationScope {
    /// Set up by an admin; every user allowed to publish may use it.
    Platform,
    /// Set up by a user for their own services.
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationStatus {
    /// The tunnel is being created or its connector has not come up yet.
    Pending,
    Ready,
    /// The token was refused, the zone was not found, the connector is down, or the domain does
    /// not lead to this Quark. `message` says which.
    Error,
}

/// Connects a Cloudflare zone, so services can be published on hostnames under it through a
/// tunnel. Nothing in the cluster needs to be reachable from the internet.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudflareSetup {
    /// A name for people, unique per owner.
    pub name: String,
    pub account_id: String,
    /// The zone, like `example.com`. It must be in that account.
    pub zone: String,
    /// The domain services are published under: the zone itself or a subdomain of it. A service
    /// `demo` of `ada` becomes `demo-ada.<domain>`. Defaults to the zone.
    #[serde(default)]
    pub domain: Option<String>,
    /// An API token that may edit Cloudflare Tunnel for the account and DNS for the zone. Stored encrypted; never returned.
    pub api_token: String,
}

impl std::fmt::Debug for CloudflareSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudflareSetup")
            .field("name", &self.name)
            .field("account_id", &self.account_id)
            .field("zone", &self.zone)
            .field("domain", &self.domain)
            .field("api_token", &"<redacted>")
            .finish()
    }
}

/// Declares a domain whose every name already reaches Quark's public gateway by a route made
/// outside Quark: a tunnel whose routes and DNS records somebody else keeps, or any proxy in
/// front of the gateway. Quark publishes services on hostnames under it and changes nothing
/// outside the cluster.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainSetup {
    /// A name for people, unique per owner.
    pub name: String,
    /// The domain services are published under. A service `demo` of `ada` becomes
    /// `demo-ada.<domain>`, so a wildcard for the domain must lead to the gateway.
    pub domain: String,
    /// The token of the Cloudflare tunnel that carries the domain. With it Quark runs the
    /// tunnel's connector; without it, whoever made the route keeps it connected. Stored
    /// encrypted; never returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_token: Option<String>,
}

impl std::fmt::Debug for DomainSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainSetup")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .field(
                "tunnel_token",
                &self.tunnel_token.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// An integration as the API returns it. Never carries credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Integration {
    pub id: String,
    /// `cloudflare`: Quark keeps a tunnel, its routes and its DNS records with an API token.
    /// `domain`: the route to the gateway was made outside Quark.
    pub kind: String,
    pub scope: IntegrationScope,
    /// The owner's username for a user's integration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub name: String,
    /// The Cloudflare account of a `cloudflare` integration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The Cloudflare zone of a `cloudflare` integration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    pub domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_id: Option<String>,
    /// Whether Quark runs the tunnel's connector for it.
    #[serde(default)]
    pub connector: bool,
    pub status: IntegrationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Hostnames currently published through it.
    pub hostnames: u32,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------------------------
// Audit
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    Ok,
    Denied,
    Error,
}

/// One entry of the audit log: who did what to what. Never carries secret values or request bodies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: i64,
    pub at: DateTime<Utc>,
    /// The username, or `system` for what the platform did by itself.
    pub actor: String,
    /// The actor's profile picture, while they exist and have one. See `User::avatar_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_avatar_url: Option<String>,
    /// The name of the API token used, if one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The coding agent the request said it came from, if any. Attribution only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// A stable code like `job.submit`, `service.expose` or `user.policy`.
    pub action: String,
    /// What it was done to, like `j-4kz7n2qf8m` or a username.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub outcome: AuditOutcome,
    /// One line for people.
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Manifests
// ---------------------------------------------------------------------------------------------

/// Several things applied together: a pipeline. Jobs may name each other in `after`, and
/// dashboards and controls may name the manifest's jobs and services, by `name`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Groups everything in the manifest. Applying the same pipeline name again is refused while
    /// work from the earlier apply is unfinished, unless `replace` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<JobSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServiceSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dashboards: Vec<DashboardSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<ControlSpec>,
}

impl Manifest {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
            && self.services.is_empty()
            && self.dashboards.is_empty()
            && self.controls.is_empty()
    }

    /// Problems of the manifest as a whole: duplicate names, references to things that are not in
    /// it, and dependency cycles. The specs inside are validated one by one elsewhere.
    pub fn validate(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        if self.is_empty() {
            out.push(Violation::new(
                "",
                "empty_manifest",
                "The manifest has no jobs, services, dashboards or controls.",
            ));
        }
        if let Some(p) = &self.pipeline
            && let Err(e) = validate_name("pipeline name", p)
        {
            out.push(Violation::new("pipeline", "invalid_name", e.to_string()));
        }
        let mut job_names = std::collections::BTreeMap::new();
        for (i, j) in self.jobs.iter().enumerate() {
            if job_names.insert(j.name.as_str(), i).is_some() {
                out.push(Violation::new(
                    format!("jobs[{i}].name"),
                    "duplicate_name",
                    format!("Two jobs in the manifest are named \"{}\".", j.name),
                ));
            }
        }
        let mut service_names = std::collections::BTreeSet::new();
        for (i, s) in self.services.iter().enumerate() {
            if !service_names.insert(s.name.as_str()) {
                out.push(Violation::new(
                    format!("services[{i}].name"),
                    "duplicate_name",
                    format!("Two services in the manifest are named \"{}\".", s.name),
                ));
            }
        }
        // Cycles among jobs that reference each other by name. Ids of existing jobs cannot form one.
        let n = self.jobs.len();
        let edges: Vec<Vec<usize>> = self
            .jobs
            .iter()
            .map(|j| {
                j.after
                    .iter()
                    .filter_map(|a| job_names.get(a.as_str()).copied())
                    .collect()
            })
            .collect();
        // 0 = unvisited, 1 = on the current path, 2 = done.
        let mut mark = vec![0u8; n];
        fn visit(v: usize, edges: &[Vec<usize>], mark: &mut [u8]) -> bool {
            if mark[v] == 1 {
                return true;
            }
            if mark[v] == 2 {
                return false;
            }
            mark[v] = 1;
            let cyclic = edges[v].iter().any(|&w| visit(w, edges, mark));
            mark[v] = 2;
            cyclic
        }
        for v in 0..n {
            if mark[v] == 0 && visit(v, &edges, &mut mark) {
                out.push(Violation::new(
                    format!("jobs[{v}].after"),
                    "dependency_cycle",
                    format!(
                        "The job \"{}\" comes after itself through its after chain.",
                        self.jobs[v].name
                    ),
                ));
                break;
            }
        }
        out
    }
}

/// What applying a manifest would do. Returned by a dry run, and alongside the result of a real one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// One per job of the manifest, in order.
    pub jobs: Vec<PlannedItem>,
    /// One per service of the manifest, in order.
    pub services: Vec<PlannedItem>,
    #[serde(default)]
    pub dashboards: Vec<PlannedPage>,
    #[serde(default)]
    pub controls: Vec<PlannedPage>,
    /// Missing references, once per name, without secret values.
    #[serde(default)]
    pub missing_secrets: Vec<String>,
    /// The most the jobs can cost together, one attempt each. Services are not in it.
    pub max_cost: Cu,
    /// Units per hour the services hold while they run. What a service can cost over its
    /// lifetime is in its own estimate.
    pub service_rate: Cu,
    /// Problems that stop the manifest from being applied, with the path of the offending field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<Violation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Nothing stops it.
    pub ok: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedItem {
    pub name: String,
    pub estimate: Estimate,
    /// Only services have gateway addresses. An empty list means no address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub urls: Option<Vec<ServiceUrl>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    Create,
    Replace,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedPage {
    pub name: String,
    pub action: PlanAction,
    /// Only controls have gateway addresses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub urls: Option<Vec<ServiceUrl>>,
}

/// What applying a manifest created.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<String>,
    pub jobs: Vec<Job>,
    pub services: Vec<Service>,
    pub dashboards: Vec<Dashboard>,
    pub controls: Vec<Control>,
    pub plan: Plan,
}

/// A pipeline: everything one manifest created, with one state for the lot. It is its newest
/// work: a job whose name was submitted again, or whose pipeline was applied again with jobs, is
/// no longer the pipeline's, though it stays a job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pipeline {
    pub name: String,
    pub owner: String,
    /// The owner's profile picture, when they have one. See `User::avatar_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_avatar_url: Option<String>,
    /// `running` while any job is unfinished, then `succeeded`, `failed` or `cancelled`.
    pub state: String,
    /// One job per stage, in the order the manifest lists them.
    pub jobs: Vec<Job>,
    pub services: Vec<Service>,
    pub dashboards: Vec<Dashboard>,
    pub controls: Vec<Control>,
    pub cu: crate::job::CuInfo,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------------------------
// Change events
// ---------------------------------------------------------------------------------------------

/// Something changed. Sent on the event stream so a client knows what to fetch again; it does not
/// carry the new state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// What kind of thing changed: `jobs`, `services`, `pipelines`, `queue`, `nodes`, `users`,
    /// `images`, `registry`, `secrets`, `volumes`, `dashboards`, `integrations`, `controls`,
    /// `routes` or `settings`. `resync` means changes were missed: fetch everything again.
    pub topic: String,
    /// The id of the thing that changed, when it is one thing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The owner's username, so a client can ignore other people's changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::Resources;

    fn job(name: &str, after: &[&str]) -> JobSpec {
        let mut j = JobSpec::new(name, "ada/train:1", Resources::new(1000, 1024, 0));
        j.after = after.iter().map(|s| s.to_string()).collect();
        j
    }

    #[test]
    fn manifest_reads_from_yaml() {
        let yaml = r#"
pipeline: resnet
jobs:
  - name: prep
    image: ada/prep:1
    resources: {cpu: 1, memory: 2Gi}
    max_runtime: 30m
  - name: train
    image: ada/train:1
    resources: {cpu: 4, memory: 8Gi}
    max_runtime: 6h
    priority: high
    after: [prep]
    metrics: {port: 9090}
services:
  - name: board
    image: ada/board:1
    port: 6006
    resources: {cpu: 500m, memory: 512Mi}
    ttl: 6h
dashboards:
  - name: training
    target: {job: train}
    charts:
      - {title: Loss, query: 'train_loss{quark_job="$job"}'}
controls:
  - name: train-control
    jobs: [train]
    actions: [stop, start]
    expose:
      public: true
      access: {mode: password, secret: control-password}
"#;
        let m: Manifest = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(m.jobs.len(), 2);
        assert_eq!(m.jobs[1].metrics.as_ref().unwrap().path, "/metrics");
        assert!(m.validate().is_empty(), "{:?}", m.validate());
        assert!(m.dashboards[0].validate().is_empty());
        assert!(m.controls[0].validate().is_empty());
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Manifest>(&json).unwrap(), m);
    }

    #[test]
    fn manifest_finds_duplicates_and_cycles() {
        let m = Manifest {
            jobs: vec![
                job("a", &["c"]),
                job("b", &["a"]),
                job("c", &["b"]),
                job("a", &[]),
            ],
            ..Manifest::default()
        };
        let codes: Vec<String> = m.validate().into_iter().map(|v| v.code).collect();
        assert!(codes.contains(&"duplicate_name".to_string()), "{codes:?}");

        let m = Manifest {
            jobs: vec![job("a", &["c"]), job("b", &["a"]), job("c", &["b"])],
            ..Manifest::default()
        };
        let codes: Vec<String> = m.validate().into_iter().map(|v| v.code).collect();
        assert_eq!(codes, ["dependency_cycle"]);

        let m = Manifest {
            jobs: vec![
                job("a", &[]),
                job("b", &["a", "j-0000000000"]),
                job("c", &["a", "b"]),
            ],
            ..Manifest::default()
        };
        assert!(
            m.validate().is_empty(),
            "a diamond and an outside id are fine"
        );

        assert_eq!(Manifest::default().validate()[0].code, "empty_manifest");
        let m = Manifest {
            jobs: vec![job("a", &["a"])],
            ..Manifest::default()
        };
        assert_eq!(m.validate()[0].code, "dependency_cycle");
    }

    #[test]
    fn secrets_and_tokens_do_not_print() {
        let s = SetSecret {
            value: "hunter2".into(),
        };
        assert!(!format!("{s:?}").contains("hunter2"));
        let c = CloudflareSetup {
            name: "main".into(),
            account_id: "a".into(),
            zone: "example.com".into(),
            domain: None,
            api_token: "cf-secret".into(),
        };
        assert!(!format!("{c:?}").contains("cf-secret"));
        let d = DomainSetup {
            name: "main".into(),
            domain: "apps.example.com".into(),
            tunnel_token: Some("tunnel-secret".into()),
        };
        let printed = format!("{d:?}");
        assert!(!printed.contains("tunnel-secret"));
        assert!(printed.contains("apps.example.com"));
    }

    #[test]
    fn an_integration_made_outside_quark_has_no_account_or_zone() {
        let v = serde_json::json!({
            "id": "int-4kz7n2qf8m", "kind": "domain", "scope": "platform", "name": "main",
            "domain": "apps.example.com", "status": "ready", "hostnames": 0,
            "created_at": "2026-01-01T00:00:00Z",
        });
        let i: Integration = serde_json::from_value(v.clone()).unwrap();
        assert_eq!((i.account_id, i.zone, i.connector), (None, None, false));
        let i: Integration = serde_json::from_value(v).unwrap();
        assert_eq!(serde_json::to_value(&i).unwrap().get("account_id"), None);
        let setup: DomainSetup = serde_json::from_value(
            serde_json::json!({"name": "main", "domain": "apps.example.com"}),
        )
        .unwrap();
        assert!(setup.tunnel_token.is_none());
    }

    #[test]
    fn dashboards_validate() {
        let mut d = DashboardSpec {
            name: "training".into(),
            title: None,
            target: DashboardTarget::default(),
            charts: vec![],
        };
        assert_eq!(d.validate()[0].code, "no_charts");
        d.charts.push(Chart {
            title: "".into(),
            query: " ".into(),
            kind: ChartKind::Stat,
            unit: None,
            legend: None,
            width: Some(30),
        });
        let codes: Vec<String> = d.validate().into_iter().map(|v| v.code).collect();
        assert_eq!(codes, ["title_required", "query_required", "invalid_width"]);
    }

    #[test]
    fn retention_default_keeps_recent_and_latest() {
        let r = Retention::default();
        assert_eq!(r.keep_last, Some(10));
        assert_eq!(r.keep_tags, ["latest"]);
        let parsed: Retention = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed.keep_last, None);
        assert_eq!(parsed.untagged_after, DurationSecs::from_hours(24));
    }
}
