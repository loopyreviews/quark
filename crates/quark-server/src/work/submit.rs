//! Submission: `POST /jobs`, `POST /services`, `POST /estimate`, `PATCH /services/{id}`,
//! `POST /apply`, and their dry runs.
//!
//! Every problem is collected, in this order, before anything is written:
//!
//! 1. defaults from `Settings.defaults` fill what the spec leaves out;
//! 2. the model's validation;
//! 3. policy: the owner's limits and permissions, their queued-job and service limits, pools,
//!    and the native runtime (only where the platform has one);
//! 4. references: `after` (the caller's own jobs, or any job for an admin; by id, or by name
//!    meaning their newest job of that name, or a job of the same manifest), secrets and volumes
//!    (the caller's), and the image;
//! 5. `quark-sched`: `unschedulable` when no set of nodes could ever hold it, `quota_exceeded`
//!    when its reservation alone is more than a limit, and the estimate.
//!
//! A dry run answers with the estimate or plan, problems included. Otherwise the first kind of
//! problem found decides the error (validation, then policy, then a refusal such as a hostname
//! clash, then unschedulable, then quota), and every violation is listed with it.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, TimeDelta, Utc};
use quark_model::cu::WindowKind;
use quark_model::ids::{IdKind, is_id, new_id};
use quark_model::{
    Access, ApiError, Applied, Cu, ErrorCode, Estimate, Job, JobSpec, JobState, Manifest, Memory,
    Plan, PlannedItem, Policy, Runtime, Service, ServicePatch, ServiceSpec, Violation, job::reason,
};
use quark_sched::Snapshot;
use quark_store::{NewJob, NewService, RouteRow, ServiceRow, Tx, UserRow};

use crate::audit::Actor;
use crate::error::AppError;
use crate::seams::{self, ApplyContext};
use crate::state::AppState;
use crate::work::{exposure, ops, snapshot, views};

/// What one piece of work holds, for the quota check that refuses work which could never fit.
#[derive(Clone, Copy, Debug)]
pub struct Charge {
    /// Units per hour.
    pub rate: Cu,
    /// How long it may run; `None` for a persistent service, which is renewed window by window.
    pub runtime: Option<quark_model::DurationSecs>,
    /// A service starts at once; a job may wait in the queue and start in any window.
    pub starts_now: bool,
}

impl Charge {
    /// The most this work could charge to a single window of `kind`.
    ///
    /// A persistent service is reserved only to the end of the current window, as `quark-sched`
    /// admits it. Work that starts now is charged what overlaps each window it touches. A queued
    /// job may start anywhere, so it is charged its whole runtime, up to the window's length.
    pub fn most_in_one(&self, kind: WindowKind, now: DateTime<Utc>) -> Cu {
        let per_sec = self.rate.0 / 3600.0;
        let current = quark_model::Window::containing(kind, now);
        let Some(runtime) = self.runtime else {
            return Cu(per_sec * current.overlap_secs(now, current.end));
        };
        let length = TimeDelta::seconds(i64::try_from(runtime.0).unwrap_or(i64::MAX / 1000));
        if !self.starts_now {
            let window = (current.end - current.start).num_milliseconds() as f64 / 1000.0;
            return Cu(per_sec * (runtime.0 as f64).min(window));
        }
        let end = now
            .checked_add_signed(length)
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        let mut most = 0.0f64;
        let mut w = current;
        while w.start < end {
            most = most.max(w.overlap_secs(now, end));
            w = quark_model::Window::containing(kind, w.end);
        }
        Cu(per_sec * most)
    }
}

/// Every problem with a submission, by kind.
#[derive(Debug, Default)]
pub struct Problems {
    missing_secrets: Vec<String>,
    validation: Vec<Violation>,
    policy: Vec<Violation>,
    refusals: Vec<(String, ApiError)>,
    unschedulable: Vec<Violation>,
    quota: Vec<Violation>,
}

impl Problems {
    fn has(&self, v: &Violation) -> bool {
        [
            &self.validation,
            &self.policy,
            &self.unschedulable,
            &self.quota,
        ]
        .iter()
        .any(|list| list.iter().any(|x| x.field == v.field && x.code == v.code))
    }

    fn refuse(&mut self, field: &str, e: ApiError) {
        // A refusal that already names the fields at fault keeps them, with their own codes.
        if e.code == ErrorCode::ValidationFailed && !e.violations.is_empty() {
            self.validation.extend(e.violations);
            return;
        }
        self.refusals.push((field.to_string(), e));
    }

    /// Adds what `quark-sched`'s estimate found that the earlier steps did not.
    fn add_estimate(&mut self, est: &Estimate) {
        for v in &est.violations {
            if self.has(v) {
                continue;
            }
            match v.code.as_str() {
                reason::UNSCHEDULABLE => self.unschedulable.push(v.clone()),
                _ => self.policy.push(v.clone()),
            }
        }
    }

    /// Quota violations when the reservation alone is more than a limit: when what the work could
    /// charge to a single week or month is more than that window's limit, it could never start.
    fn add_reservation(
        &mut self,
        field: &str,
        work: &[Charge],
        est: &Estimate,
        now: DateTime<Utc>,
        what: &str,
    ) {
        for w in [&est.week, &est.month] {
            let Some(limit) = w.limit else { continue };
            let cost = Cu(work.iter().map(|c| c.most_in_one(w.kind, now).0).sum());
            if cost.0 > limit.0 + 1e-9 {
                let window = match w.kind {
                    WindowKind::Week => "weekly",
                    WindowKind::Month => "monthly",
                };
                self.quota.push(Violation::new(
                    field,
                    "quota_exceeded",
                    format!(
                        "{what} can cost up to {cost} compute units in one {}, more than the {window} limit of {limit}. Ask for less, or a shorter runtime.",
                        match w.kind {
                            WindowKind::Week => "week",
                            WindowKind::Month => "month",
                        }
                    ),
                ));
            }
        }
    }

    /// Puts every violation under `prefix`, like `jobs[1]`.
    fn under(mut self, prefix: &str) -> Problems {
        let fix = |list: &mut Vec<Violation>| {
            for v in list.iter_mut() {
                *v = v.clone().under(prefix);
            }
        };
        fix(&mut self.validation);
        fix(&mut self.policy);
        fix(&mut self.unschedulable);
        fix(&mut self.quota);
        for (f, _) in self.refusals.iter_mut() {
            *f = if f.is_empty() {
                prefix.to_string()
            } else {
                format!("{prefix}.{f}")
            };
        }
        self
    }

    fn extend(&mut self, other: Problems) {
        self.missing_secrets.extend(other.missing_secrets);
        self.validation.extend(other.validation);
        self.policy.extend(other.policy);
        self.refusals.extend(other.refusals);
        self.unschedulable.extend(other.unschedulable);
        self.quota.extend(other.quota);
    }

    pub fn is_empty(&self) -> bool {
        self.validation.is_empty()
            && self.policy.is_empty()
            && self.refusals.is_empty()
            && self.unschedulable.is_empty()
            && self.quota.is_empty()
    }

    /// Every violation, a refusal as one with its error's code.
    pub fn violations(&self) -> Vec<Violation> {
        let mut all = self.validation.clone();
        all.extend(self.policy.iter().cloned());
        for (field, e) in &self.refusals {
            all.push(Violation::new(
                field.clone(),
                code_str(e.code),
                e.message.clone(),
            ));
        }
        all.extend(self.unschedulable.iter().cloned());
        all.extend(self.quota.iter().cloned());
        all
    }

    /// The error these problems make, if any.
    pub fn error(self) -> Option<AppError> {
        let all = self.violations();
        if !self.validation.is_empty() {
            return Some(ApiError::validation(all).into());
        }
        if !self.policy.is_empty() {
            return Some(ApiError::policy(all).into());
        }
        if let Some((_, e)) = self.refusals.into_iter().next() {
            return Some(e.violations(all).into());
        }
        if let Some(first) = self.unschedulable.first() {
            return Some(
                ApiError::new(ErrorCode::Unschedulable, first.message.clone())
                    .violations(all)
                    .into(),
            );
        }
        if let Some(first) = self.quota.first() {
            return Some(
                ApiError::quota(first.message.clone())
                    .violations(all)
                    .into(),
            );
        }
        None
    }
}

fn code_str(code: ErrorCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "refused".into())
}

/// What a submission comes to.
// A return value that is matched at once; boxing either side would buy nothing.
#[allow(clippy::large_enum_variant)]
pub enum Outcome<T> {
    Created(T),
    DryRun(Estimate),
}

/// Who submits, and for whom.
pub struct Submitter<'a> {
    pub actor: &'a Actor,
    pub owner: &'a UserRow,
    /// Admins may name any job in `after`.
    pub admin: bool,
}

/// A volume a submission creates.
#[derive(Clone, Debug)]
struct NewVolume {
    name: String,
    size: Memory,
}

/// A job ready to insert.
struct JobDraft {
    id: String,
    spec: JobSpec,
    max_runtime: quark_model::DurationSecs,
    retries: u32,
    image: String,
    estimate: Estimate,
    volumes: Vec<NewVolume>,
}

/// A service ready to insert.
struct ServiceDraft {
    id: String,
    spec: ServiceSpec,
    image: String,
    estimate: Estimate,
    expires_at: Option<DateTime<Utc>>,
    routes: Vec<RouteRow>,
    volumes: Vec<NewVolume>,
}

fn after_ttl(now: DateTime<Utc>, d: quark_model::DurationSecs) -> Option<DateTime<Utc>> {
    let secs = i64::try_from(d.secs()).ok()?;
    now.checked_add_signed(TimeDelta::try_seconds(secs)?)
}

async fn check_secrets(
    state: &AppState,
    owner: &UserRow,
    names: impl Iterator<Item = (String, String)>,
    p: &mut Problems,
) -> anyhow::Result<()> {
    for (field, name) in names {
        if state.store.sealed_secret(&owner.id, &name).await?.is_none() {
            p.missing_secrets.push(name.clone());
            p.validation.push(Violation::new(
                field,
                "not_found",
                format!(
                    "There is no secret called {name}. Create it with PUT /secrets/{name} first."
                ),
            ));
        }
    }
    Ok(())
}

async fn check_volumes(
    state: &AppState,
    owner: &UserRow,
    mounts: &[quark_model::VolumeMount],
    creating: &mut Vec<NewVolume>,
    p: &mut Problems,
) -> anyhow::Result<Vec<NewVolume>> {
    let mut mine = Vec::new();
    for (i, m) in mounts.iter().enumerate() {
        if state.store.volume(&owner.id, &m.name).await?.is_some()
            || creating.iter().any(|v| v.name == m.name)
        {
            continue;
        }
        match m.size {
            Some(size) if size.is_zero() => p.validation.push(Violation::new(
                format!("volumes[{i}].size"),
                "invalid_size",
                format!(
                    "The volume {} does not exist yet. Give a size above zero to create it.",
                    m.name
                ),
            )),
            Some(size) => {
                let v = NewVolume {
                    name: m.name.clone(),
                    size,
                };
                creating.push(v.clone());
                mine.push(v);
            }
            None => p.validation.push(Violation::new(
                format!("volumes[{i}].size"),
                "required",
                format!(
                    "The volume {} does not exist yet. Give a size to create it.",
                    m.name
                ),
            )),
        }
    }
    Ok(mine)
}

async fn resolve_image(
    state: &AppState,
    owner: &UserRow,
    image: &str,
    arches: Vec<String>,
    p: &mut Problems,
) -> String {
    match state
        .seams
        .image_resolver()
        .resolve_for(state, owner, image, &arches)
        .await
    {
        Ok(r) => r.reference,
        Err(e) => {
            if e.code == ErrorCode::ValidationFailed && !e.violations.is_empty() {
                p.validation.extend(e.violations);
            } else {
                p.refuse("image", e);
            }
            image.to_string()
        }
    }
}

/// Resolves `after` to job ids: a job of the same manifest by name, any visible job by id, or the
/// owner's newest job of that name.
async fn resolve_after(
    state: &AppState,
    who: &Submitter<'_>,
    after: &[String],
    manifest_jobs: &BTreeMap<String, String>,
    p: &mut Problems,
) -> anyhow::Result<Vec<String>> {
    let mut ids = Vec::with_capacity(after.len());
    for (i, a) in after.iter().enumerate() {
        if let Some(id) = manifest_jobs.get(a) {
            ids.push(id.clone());
            continue;
        }
        let found = if is_id(IdKind::Job, a) {
            state
                .store
                .job_by_id(a)
                .await?
                .filter(|j| who.admin || j.user_id == who.owner.id)
        } else {
            state.store.newest_job_named(&who.owner.id, a).await?
        };
        match found {
            Some(j) => ids.push(j.id),
            None => p.validation.push(Violation::new(
                format!("after[{i}]"),
                "not_found",
                format!("There is no job {a} to wait for."),
            )),
        }
    }
    Ok(ids)
}

fn native_offered(state: &AppState, snap: &Snapshot) -> bool {
    state.config.native_runtime_class.is_some()
        && snap
            .nodes
            .iter()
            .any(|n| n.runtimes.contains(&Runtime::Native))
}

/// Steps 1 to 5 for one job.
async fn draft_job(
    state: &AppState,
    who: &Submitter<'_>,
    policy: &Policy,
    mut spec: JobSpec,
    manifest_jobs: &BTreeMap<String, String>,
    creating: &mut Vec<NewVolume>,
    snap: &Snapshot,
) -> anyhow::Result<(JobDraft, Problems)> {
    let mut p = Problems::default();
    let defaults = &snap.settings.defaults;
    let max_runtime = spec.max_runtime.unwrap_or(defaults.job_max_runtime);
    let retries = spec.retries.unwrap_or(defaults.job_retries);
    spec.max_runtime = Some(max_runtime);
    spec.retries = Some(retries);

    p.validation.extend(spec.validate());
    p.policy.extend(policy.check_job(&spec, max_runtime));
    if spec.runtime == Runtime::Native && !native_offered(state, snap) {
        p.unschedulable.push(Violation::new(
            "runtime",
            reason::UNSCHEDULABLE,
            "No node on this platform offers the native runtime. Run the job in a container.",
        ));
    }

    spec.after = resolve_after(state, who, &spec.after, manifest_jobs, &mut p).await?;
    check_secrets(
        state,
        who.owner,
        spec.secrets
            .iter()
            .enumerate()
            .map(|(i, s)| (format!("secrets[{i}].name"), s.name.clone())),
        &mut p,
    )
    .await?;
    let volumes = check_volumes(state, who.owner, &spec.volumes, creating, &mut p).await?;
    let image = match (&spec.runtime, &spec.image) {
        (Runtime::Container, Some(image)) => {
            resolve_image(
                state,
                who.owner,
                image,
                crate::images::candidates(
                    snap,
                    who.owner,
                    &spec.node,
                    &spec.pool,
                    spec.resources,
                    &spec.volumes,
                ),
                &mut p,
            )
            .await
        }
        _ => String::new(),
    };

    let estimate = quark_sched::estimate(&spec, &who.owner.username, snap);
    p.add_estimate(&estimate);
    p.add_reservation("", &[job_charge(&estimate)], &estimate, snap.now, "The job");
    Ok((
        JobDraft {
            id: new_id(IdKind::Job),
            spec,
            max_runtime,
            retries,
            image,
            estimate,
            volumes,
        },
        p,
    ))
}

/// Steps 1 to 5 for one service.
#[allow(clippy::too_many_arguments)]
async fn draft_service(
    state: &AppState,
    who: &Submitter<'_>,
    policy: &Policy,
    mut spec: ServiceSpec,
    services_before: usize,
    replacing: &BTreeMap<String, String>,
    creating: &mut Vec<NewVolume>,
    snap: &Snapshot,
) -> anyhow::Result<(ServiceDraft, Problems)> {
    let mut p = Problems::default();
    let id = new_id(IdKind::Service);
    let ttl = spec.ttl.unwrap_or(snap.settings.defaults.service_ttl);
    if spec.persistent {
        spec.ttl = None;
    } else {
        spec.ttl = Some(ttl);
    }

    p.validation.extend(spec.validate());
    p.policy.extend(policy.check_service(&spec, ttl));
    if services_before >= policy.max_services as usize {
        p.policy.push(Violation::new(
            "",
            "service_limit",
            format!(
                "The owner already has {services_before} services, the most their policy allows. Delete one first."
            ),
        ));
    }

    if !replacing.contains_key(&spec.name)
        && state
            .store
            .service_by_name(&who.owner.id, &spec.name)
            .await?
            .is_some()
    {
        p.refuse(
            "name",
            ApiError::conflict(format!("There is already a service called {}.", spec.name))
                .hint("Choose another name, or change the existing service with PATCH."),
        );
    }
    let mut secret_names: Vec<(String, String)> = spec
        .secrets
        .iter()
        .enumerate()
        .map(|(i, s)| (format!("secrets[{i}].name"), s.name.clone()))
        .collect();
    if let Access::Password { secret } = &spec.expose.access {
        secret_names.push(("expose.access.secret".into(), secret.clone()));
    }
    check_secrets(state, who.owner, secret_names.into_iter(), &mut p).await?;
    let volumes = check_volumes(state, who.owner, &spec.volumes, creating, &mut p).await?;
    let image = resolve_image(
        state,
        who.owner,
        &spec.image,
        crate::images::candidates(
            snap,
            who.owner,
            &spec.node,
            &spec.pool,
            spec.resources,
            &spec.volumes,
        ),
        &mut p,
    )
    .await;
    // Everything a replace removes gives up its hostnames in the same transaction.
    let going: BTreeSet<String> = replacing.values().cloned().collect();
    let routes = match exposure::plan_routes(state, who.owner, &spec, &id, &going).await {
        Ok(r) => r,
        Err(e) => {
            p.refuse("expose", e.api().clone());
            Vec::new()
        }
    };

    let mut estimate = quark_sched::estimate_service(&spec, &who.owner.username, snap);
    p.add_estimate(&estimate);
    p.add_reservation(
        "",
        &[service_charge(&spec, &estimate)],
        &estimate,
        snap.now,
        "The service",
    );
    if p.is_empty() {
        // Services do not queue: they need their quota now. Room may come later.
        match quark_sched::admit_service(&spec, &who.owner.username, snap) {
            Ok(_) => {}
            Err(quark_sched::AdmissionError::Quota(m)) => {
                p.quota.push(Violation::new("", reason::QUOTA, m))
            }
            Err(quark_sched::AdmissionError::Capacity(m)) => estimate
                .warnings
                .push(format!("{m} The service will deploy when room appears.")),
        }
    }
    let expires_at = if spec.persistent {
        None
    } else {
        after_ttl(snap.now, ttl)
    };
    Ok((
        ServiceDraft {
            id,
            spec,
            image,
            estimate,
            expires_at,
            routes,
            volumes,
        },
        p,
    ))
}

fn with_violations(mut est: Estimate, p: &Problems) -> Estimate {
    let all = p.violations();
    for v in all {
        if !est
            .violations
            .iter()
            .any(|x| x.field == v.field && x.code == v.code)
        {
            est.violations.push(v);
        }
    }
    est
}

async fn insert_volumes(
    tx: &mut Tx,
    owner: &UserRow,
    volumes: &[NewVolume],
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    for v in volumes {
        tx.create_volume(&new_id(IdKind::Volume), &owner.id, &v.name, v.size, now)
            .await?;
    }
    Ok(())
}

async fn insert_job(
    tx: &mut Tx,
    owner: &UserRow,
    d: &JobDraft,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    insert_volumes(tx, owner, &d.volumes, now).await?;
    tx.insert_job(&NewJob {
        id: d.id.clone(),
        user_id: owner.id.clone(),
        spec: d.spec.clone(),
        max_runtime: d.max_runtime,
        retries: d.retries,
        image: d.image.clone(),
        cu_rate: d.estimate.rate.0,
        submitted_at: now,
    })
    .await?;
    tx.add_event(&d.id, now, "submitted", "Submitted to the queue.")
        .await?;
    Ok(())
}

async fn insert_service(
    tx: &mut Tx,
    owner: &UserRow,
    d: &ServiceDraft,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    insert_volumes(tx, owner, &d.volumes, now).await?;
    match tx
        .insert_service(&NewService {
            id: d.id.clone(),
            user_id: owner.id.clone(),
            spec: d.spec.clone(),
            image: d.image.clone(),
            cu_rate: d.estimate.rate.0,
            created_at: now,
            expires_at: d.expires_at,
        })
        .await
    {
        Ok(()) => {}
        Err(quark_store::StoreError::Conflict { .. }) => {
            return Err(ApiError::conflict(format!(
                "There is already a service called {}.",
                d.spec.name
            ))
            .into());
        }
        Err(e) => return Err(e.into()),
    }
    exposure::insert_routes(tx, &d.routes).await?;
    tx.add_event(&d.id, now, "created", "Created.").await?;
    Ok(())
}

fn job_charge(e: &Estimate) -> Charge {
    Charge {
        rate: e.rate,
        runtime: Some(e.max_runtime),
        starts_now: false,
    }
}

fn service_charge(spec: &ServiceSpec, e: &Estimate) -> Charge {
    Charge {
        rate: e.rate,
        runtime: (!spec.persistent).then_some(e.max_runtime),
        starts_now: true,
    }
}

/// The estimate of a job, for `POST /estimate` and dry runs.
pub async fn estimate_job(
    state: &AppState,
    who: &Submitter<'_>,
    spec: JobSpec,
) -> Result<Estimate, AppError> {
    let world = snapshot::world(state).await?;
    let policy = state.policy_of(who.owner);
    let mut creating = Vec::new();
    let (d, p) = draft_job(
        state,
        who,
        &policy,
        spec,
        &BTreeMap::new(),
        &mut creating,
        &world.snap,
    )
    .await?;
    Ok(with_violations(d.estimate, &p))
}

/// `POST /jobs`.
pub async fn submit_job(
    state: &AppState,
    who: &Submitter<'_>,
    spec: JobSpec,
    dry_run: bool,
) -> Result<Outcome<Job>, AppError> {
    let _pin = crate::images::submitting(state).await;
    let world = snapshot::world(state).await?;
    let policy = state.policy_of(who.owner);
    let mut creating = Vec::new();
    let (d, p) = draft_job(
        state,
        who,
        &policy,
        spec,
        &BTreeMap::new(),
        &mut creating,
        &world.snap,
    )
    .await?;
    if dry_run {
        return Ok(Outcome::DryRun(with_violations(d.estimate, &p)));
    }
    if let Some(e) = p.error() {
        return Err(e);
    }
    let now = state.now();
    let mut tx = state.store.begin().await?;
    insert_job(&mut tx, who.owner, &d, now).await?;
    tx.commit().await?;
    state
        .audit(
            who.actor,
            "job.submit",
            Some(&d.id),
            quark_model::AuditOutcome::Ok,
            format!("Submitted job {} ({}).", d.spec.name, d.id),
        )
        .await;
    state
        .hub
        .changed("jobs", Some(&d.id), Some(&who.owner.username));
    state.hub.changed("queue", None, None);
    state.wake.jobs();
    let row = state
        .store
        .job_by_id(&d.id)
        .await?
        .ok_or_else(|| AppError::internal(anyhow::anyhow!("a job vanished after insert")))?;
    Ok(Outcome::Created(views::job_view(state, &row, true).await?))
}

/// `POST /services`.
pub async fn submit_service(
    state: &AppState,
    who: &Submitter<'_>,
    spec: ServiceSpec,
    dry_run: bool,
) -> Result<Outcome<Service>, AppError> {
    let _pin = crate::images::submitting(state).await;
    let world = snapshot::world(state).await?;
    let policy = state.policy_of(who.owner);
    let count = state.store.live_services_of(&who.owner.id).await?.len();
    let mut creating = Vec::new();
    let (d, p) = draft_service(
        state,
        who,
        &policy,
        spec,
        count,
        &BTreeMap::new(),
        &mut creating,
        &world.snap,
    )
    .await?;
    if dry_run {
        return Ok(Outcome::DryRun(with_violations(d.estimate, &p)));
    }
    if let Some(e) = p.error() {
        return Err(e);
    }
    let now = state.now();
    let mut tx = state.store.begin().await?;
    insert_service(&mut tx, who.owner, &d, now).await?;
    tx.commit().await?;
    state
        .audit(
            who.actor,
            "service.create",
            Some(&d.id),
            quark_model::AuditOutcome::Ok,
            format!("Created service {} ({}).", d.spec.name, d.id),
        )
        .await;
    state
        .hub
        .changed("services", Some(&d.id), Some(&who.owner.username));
    if !d.routes.is_empty() {
        exposure::changed(state);
    }
    state.wake.services();
    let row =
        state.store.service_by_id(&d.id).await?.ok_or_else(|| {
            AppError::internal(anyhow::anyhow!("a service vanished after insert"))
        })?;
    Ok(Outcome::Created(views::service_view(state, &row).await?))
}

/// `PATCH /services/{id}`: the service as `patch` leaves it, estimated against a platform where
/// its own replicas are not holding anything, so it is charged only for what it adds.
pub async fn patch_service(
    state: &AppState,
    who: &Submitter<'_>,
    row: &ServiceRow,
    patch: ServicePatch,
    dry_run: bool,
) -> Result<Outcome<Service>, AppError> {
    let _pin = crate::images::submitting(state).await;
    let now = state.now();
    let policy = state.policy_of(who.owner);
    let mut spec = row.spec.clone();
    let mut p = Problems::default();
    let mut image = row.image.clone();
    if let Some(i) = &patch.image {
        spec.image = i.clone();
    }
    if let Some(r) = patch.replicas {
        spec.replicas = r;
    }
    if let Some(r) = patch.resources {
        spec.resources = r;
    }
    if let Some(e) = &patch.env {
        spec.env = e.clone();
    }
    let expose_changed = patch.expose.as_ref().is_some_and(|e| *e != spec.expose);
    if let Some(e) = patch.expose {
        spec.expose = e;
    }
    if let Some(persistent) = patch.persistent {
        spec.persistent = persistent;
    }
    let mut expires_at = if spec.persistent {
        None
    } else {
        row.expires_at
    };
    if !spec.persistent && expires_at.is_none() {
        expires_at = after_ttl(
            now,
            spec.ttl.unwrap_or(state.settings().defaults.service_ttl),
        );
    }
    if let Some(extend) = patch.extend {
        let from = expires_at.unwrap_or(now).max(now);
        let wanted = after_ttl(from, extend);
        let cap = after_ttl(now, policy.max_temporary_ttl);
        expires_at = match (wanted, cap) {
            (Some(w), Some(c)) if w > c => {
                p.policy.push(Violation::new(
                    "extend",
                    "ttl_over_limit",
                    format!(
                        "A temporary service may run at most {} from now.",
                        policy.max_temporary_ttl
                    ),
                ));
                Some(c)
            }
            (w, _) => w,
        };
    }
    let ttl = expires_at
        .map(|e| quark_model::DurationSecs((e - now).num_seconds().max(1) as u64))
        .unwrap_or(state.settings().defaults.service_ttl);
    p.validation.extend(spec.validate());
    p.policy
        .extend(policy.check_service(&spec, ttl).into_iter().filter(|v| {
            // The lifetime is checked against the extension above, not the original ttl.
            !(v.field == "ttl" && patch.extend.is_none() && !patch.persistent.unwrap_or(false))
        }));
    if let Access::Password { secret } = &spec.expose.access {
        check_secrets(
            state,
            who.owner,
            std::iter::once(("expose.access.secret".to_string(), secret.clone())),
            &mut p,
        )
        .await?;
    }
    let routes = if expose_changed {
        match exposure::plan_routes(state, who.owner, &spec, &row.id, &BTreeSet::new()).await {
            Ok(r) => Some(r),
            Err(e) => {
                p.refuse("expose", e.api().clone());
                None
            }
        }
    } else {
        None
    };

    // Against what it already holds: take its own replicas out of the snapshot.
    let world = snapshot::world(state).await?;
    let mut snap = world.snap;
    snap.pods.retain(|pod| pod.id != row.id);
    if let Some(i) = &patch.image {
        image = resolve_image(
            state,
            who.owner,
            i,
            crate::images::candidates(
                &snap,
                who.owner,
                &spec.node,
                &spec.pool,
                spec.resources,
                &spec.volumes,
            ),
            &mut p,
        )
        .await;
    }
    let mut quoted = spec.clone();
    quoted.ttl = Some(ttl);
    let mut estimate = quark_sched::estimate_service(&quoted, &who.owner.username, &snap);
    p.add_estimate(&estimate);
    p.add_reservation(
        "",
        &[service_charge(&quoted, &estimate)],
        &estimate,
        snap.now,
        "The service",
    );
    if p.is_empty() {
        let grows = spec.replicas > row.spec.replicas || spec.resources != row.spec.resources;
        if grows {
            match quark_sched::admit_service(&quoted, &who.owner.username, &snap) {
                Ok(_) => {}
                Err(quark_sched::AdmissionError::Quota(m)) => {
                    p.quota.push(Violation::new("", reason::QUOTA, m))
                }
                Err(quark_sched::AdmissionError::Capacity(m)) => estimate.warnings.push(format!(
                    "{m} The new replicas will start when room appears."
                )),
            }
        }
    }
    if dry_run {
        return Ok(Outcome::DryRun(with_violations(estimate, &p)));
    }
    if let Some(e) = p.error() {
        return Err(e);
    }

    let roll = spec.image != row.spec.image
        || image != row.image
        || spec.resources != row.spec.resources
        || spec.env != row.spec.env;
    let mut tx = state.store.begin().await?;
    tx.update_service_spec(
        &row.id,
        &quark_store::SpecChange {
            spec: &spec,
            image: &image,
            cu_rate: estimate.rate.0,
            roll,
            expires_at,
        },
        now,
    )
    .await?;
    if let Some(routes) = &routes {
        tx.delete_routes(&row.id).await?;
        exposure::insert_routes(&mut tx, routes).await?;
    }
    let what = if roll {
        "Changed; its replicas roll to the new version."
    } else {
        "Changed."
    };
    tx.add_event(&row.id, now, "changed", what).await?;
    tx.commit().await?;
    state
        .audit(
            who.actor,
            "service.update",
            Some(&row.id),
            quark_model::AuditOutcome::Ok,
            format!("Changed service {} ({}).", spec.name, row.id),
        )
        .await;
    state
        .hub
        .changed("services", Some(&row.id), Some(&row.owner));
    if routes.is_some() {
        exposure::changed(state);
    }
    state.wake.services();
    let row = state
        .store
        .service_by_id(&row.id)
        .await?
        .ok_or_else(|| AppError::from(ApiError::not_found("service")))?;
    Ok(Outcome::Created(views::service_view(state, &row).await?))
}

/// When the `i`th job of a manifest counts as submitted: a millisecond after the one before it.
/// Jobs of one apply are submitted together, and the queue and every list order equals by this
/// time, so they keep the order the manifest gives them rather than that of their random ids.
fn in_order(now: DateTime<Utc>, i: usize) -> DateTime<Utc> {
    now + chrono::Duration::milliseconds(i as i64)
}

/// What `POST /apply` comes to.
pub enum ApplyOutcome {
    Applied(Box<Applied>),
    DryRun(Box<Plan>),
}

/// `POST /apply`: everything in one transaction, or nothing.
pub async fn apply(
    state: &AppState,
    who: &Submitter<'_>,
    mut manifest: Manifest,
    dry_run: bool,
    replace: bool,
) -> Result<ApplyOutcome, AppError> {
    let _pin = crate::images::submitting(state).await;
    let now = state.now();
    let mut problems = Problems::default();
    problems.validation.extend(manifest.validate());

    // Parts other modules own must be registered to be used.
    for name in seams::MANIFEST_PARTS {
        if seams::manifest_uses(&manifest, name) && state.seams.manifest_part(name).is_none() {
            return Err(ApiError::not_configured(format!(
                "This manifest has {name}, and this server has no module for {name} yet."
            ))
            .hint(format!("Remove the {name} section and apply again."))
            .into());
        }
    }
    if replace && manifest.pipeline.is_none() {
        problems.validation.push(Violation::new(
            "pipeline",
            "required",
            "Replacing needs the manifest's pipeline name.",
        ));
    }

    // The pipeline name stamps everything the manifest creates.
    if let Some(name) = &manifest.pipeline {
        for j in manifest.jobs.iter_mut() {
            j.pipeline = Some(name.clone());
        }
        for s in manifest.services.iter_mut() {
            s.pipeline = Some(name.clone());
        }
    }

    // What a replace removes: the earlier apply's unfinished jobs and its services.
    let (old_jobs, old_services) = match (&manifest.pipeline, replace) {
        (Some(name), true) => {
            let jobs: Vec<_> = state
                .store
                .pipeline_jobs(&who.owner.id, name)
                .await?
                .into_iter()
                .filter(|j| !j.state.is_terminal())
                .collect();
            let services: Vec<_> = state
                .store
                .pipeline_services(&who.owner.id, name)
                .await?
                .into_iter()
                .filter(|s| s.deleted_at.is_none())
                .collect();
            (jobs, services)
        }
        _ => (Vec::new(), Vec::new()),
    };
    // Without a replace, jobs that have not finished are not taken out of their pipeline's hands:
    // a new apply's jobs would take their place while they still run.
    if let (Some(name), false, false) = (&manifest.pipeline, replace, manifest.jobs.is_empty()) {
        let unfinished: Vec<String> = state
            .store
            .current_pipeline_jobs(&who.owner.id, name)
            .await?
            .into_iter()
            .filter(|j| !j.state.is_terminal())
            .map(|j| format!("{} ({})", j.spec.name, j.id))
            .collect();
        if !unfinished.is_empty() {
            return Err(ApiError::conflict(format!(
                "Pipeline {name} has jobs that have not finished: {}.",
                unfinished.join(", ")
            ))
            .hint(format!(
                "Wait for them (quark pipeline wait {name}), or apply with --replace to cancel them first."
            ))
            .into());
        }
    }

    // By name, the ids of the services a replace removes.
    let replacing: BTreeMap<String, String> = old_services
        .iter()
        .map(|s| (s.spec.name.clone(), s.id.clone()))
        .collect();

    let world = snapshot::world(state).await?;
    let mut snap = world.snap;
    if replace {
        // What the replace removes no longer counts against the queue or the nodes.
        let gone: BTreeSet<&str> = old_jobs
            .iter()
            .map(|j| j.id.as_str())
            .chain(old_services.iter().map(|s| s.id.as_str()))
            .collect();
        snap.jobs.retain(|j| !gone.contains(j.id.as_str()));
        snap.pods.retain(|p| !gone.contains(p.id.as_str()));
    }
    let policy = state.policy_of(who.owner);
    let mut creating = Vec::new();

    // Ids by name first, so `after` and other parts can refer to anything in the manifest.
    let mut job_ids = BTreeMap::new();
    let mut drafts = Vec::new();
    let mut planned_jobs = Vec::new();
    for (i, spec) in manifest.jobs.iter().enumerate() {
        let (d, p) = draft_job(
            state,
            who,
            &policy,
            spec.clone(),
            &job_ids,
            &mut creating,
            &snap,
        )
        .await?;
        job_ids.insert(spec.name.clone(), d.id.clone());
        // Later jobs see this one queued ahead of them: their reservations add up.
        snap.jobs.push(Job {
            id: d.id.clone(),
            owner: who.owner.username.clone(),
            owner_avatar_url: who.owner.avatar_url(),
            spec: d.spec.clone(),
            state: JobState::Queued,
            reason: None,
            message: None,
            held: false,
            queue: None,
            cu: Default::default(),
            max_runtime: d.max_runtime,
            image: None,
            attempt: 0,
            exit_code: None,
            nodes: Vec::new(),
            submitted_at: in_order(now, i),
            admitted_at: None,
            started_at: None,
            finished_at: None,
            url: None,
        });
        planned_jobs.push(PlannedItem {
            urls: None,
            name: spec.name.clone(),
            estimate: with_violations(d.estimate.clone(), &p),
        });
        problems.extend(p.under(&format!("jobs[{i}]")));
        drafts.push(d);
    }

    let existing = state.store.live_services_of(&who.owner.id).await?.len()
        - replacing.len().min(old_services.len());
    let mut service_ids = BTreeMap::new();
    let mut service_drafts = Vec::new();
    let ports = crate::exposure::ports::preview(
        state,
        who.owner,
        &manifest,
        replacing.values().cloned().collect(),
        replace,
    )
    .await?;
    let mut planned_services = Vec::new();
    for (i, spec) in manifest.services.iter().enumerate() {
        let (mut d, p) = draft_service(
            state,
            who,
            &policy,
            spec.clone(),
            existing + i,
            &replacing,
            &mut creating,
            &snap,
        )
        .await?;
        // Port allocation breaks creation-time ties by hostname. Use one instant for
        // the entire manifest so validation latency cannot change the predicted order.
        for route in &mut d.routes {
            route.created_at = now;
        }
        service_ids.insert(spec.name.clone(), d.id.clone());
        planned_services.push(PlannedItem {
            urls: Some(exposure::route_urls(state, &d.routes, &ports)),
            name: spec.name.clone(),
            estimate: with_violations(d.estimate.clone(), &p),
        });
        problems.extend(p.under(&format!("services[{i}]")));
        service_drafts.push(d);
    }

    // A plan speaks of the manifest's jobs by the names the manifest gives them: in a dry run
    // an id is of nothing that exists, and after an apply the name is still what the file says.
    for item in planned_jobs.iter_mut().chain(planned_services.iter_mut()) {
        for text in item
            .estimate
            .warnings
            .iter_mut()
            .chain(item.estimate.suggestions.iter_mut())
        {
            for (name, id) in &job_ids {
                if text.contains(id.as_str()) {
                    *text = text.replace(id.as_str(), name);
                }
            }
        }
    }

    // The plan's `max_cost` is the jobs'. A service is priced by the hour (`service_rate`) and
    // in its own estimate; everything together is what the limits are held against.
    let max_cost = Cu(drafts.iter().map(|d| d.estimate.max_cost.0).sum());
    let together = Cu(max_cost.0
        + service_drafts
            .iter()
            .map(|d| d.estimate.max_cost.0)
            .sum::<f64>());
    let service_rate = Cu(service_drafts.iter().map(|d| d.estimate.rate.0).sum());
    let mut warnings = Vec::new();
    if let Some(first) = drafts
        .first()
        .map(|d| &d.estimate)
        .or(service_drafts.first().map(|d| &d.estimate))
    {
        let work: Vec<Charge> = drafts
            .iter()
            .map(|d| job_charge(&d.estimate))
            .chain(
                service_drafts
                    .iter()
                    .map(|d| service_charge(&d.spec, &d.estimate)),
            )
            .collect();
        problems.add_reservation("", &work, first, now, "Together, the manifest's work");
        for w in [&first.week, &first.month] {
            if let Some(remaining) = w.remaining
                && together.0 > remaining.0 + 1e-9
            {
                warnings.push(format!(
                    "Together the manifest's work can cost up to {together} compute units and {remaining} remain this {}; some jobs will wait for quota.",
                    match w.kind {
                        WindowKind::Week => "week",
                        WindowKind::Month => "month",
                    }
                ));
            }
        }
    }

    let cx = ApplyContext {
        ports: &ports,
        replace,
        owner: who.owner,
        manifest: &manifest,
        pipeline: manifest.pipeline.as_deref(),
        jobs: &job_ids,
        services: &service_ids,
        dry_run,
        now,
    };
    let parts: Vec<_> = state
        .seams
        .manifest_parts()
        .into_iter()
        .filter(|p| seams::manifest_uses(&manifest, p.name()))
        .collect();
    let mut plan = Plan {
        jobs: planned_jobs,
        services: planned_services,
        dashboards: Vec::new(),
        controls: Vec::new(),
        missing_secrets: std::mem::take(&mut problems.missing_secrets),
        max_cost,
        service_rate,
        violations: Vec::new(),
        warnings,
        ok: true,
    };
    // A part's violations are policy when their code says so (`policy_...`), validation otherwise.
    for part in &parts {
        for v in part.check(state, &cx, &mut plan).await? {
            if v.code.starts_with("policy_") {
                problems.policy.push(v);
            } else {
                problems.validation.push(v);
            }
        }
    }
    plan.missing_secrets.sort();
    plan.missing_secrets.dedup();
    plan.violations = problems.violations();
    plan.ok = plan.violations.is_empty();
    if dry_run {
        return Ok(ApplyOutcome::DryRun(Box::new(plan)));
    }
    if let Some(e) = problems.error() {
        return Err(e);
    }

    let mut tx = state.store.begin().await?;
    for j in &old_jobs {
        ops::remove_job_in(&mut tx, j, "Replaced by a new apply of its pipeline.", now).await?;
    }
    for s in &old_services {
        tx.delete_service(&s.id, now).await?;
        tx.add_event(
            &s.id,
            now,
            "deleted",
            "Replaced by a new apply of its pipeline.",
        )
        .await?;
    }
    if let (Some(name), true) = (&manifest.pipeline, replace) {
        for part in state.seams.manifest_parts() {
            part.remove(state, who.owner, name, &mut tx).await?;
        }
    }
    // A manifest with jobs says what the pipeline's jobs are from here on; what an earlier apply
    // left is the pipeline's history. One without jobs adds to the pipeline and leaves them be.
    if let Some(name) = &manifest.pipeline
        && !drafts.is_empty()
    {
        tx.supersede_pipeline_jobs(&who.owner.id, name, now).await?;
    }
    for (i, d) in drafts.iter().enumerate() {
        insert_job(&mut tx, who.owner, d, in_order(now, i)).await?;
    }
    for d in &service_drafts {
        insert_service(&mut tx, who.owner, d, now).await?;
    }
    let mut applied = Applied {
        pipeline: manifest.pipeline.clone(),
        jobs: Vec::new(),
        services: Vec::new(),
        dashboards: Vec::new(),
        controls: Vec::new(),
        plan,
    };
    for part in &parts {
        part.create(state, &cx, &mut tx, &mut applied).await?;
    }
    tx.commit().await?;

    for part in &parts {
        part.after_commit(state, &applied).await;
    }
    for d in &drafts {
        if let Some(row) = state.store.job_by_id(&d.id).await? {
            applied.jobs.push(views::job_view(state, &row, true).await?);
        }
    }
    for d in &service_drafts {
        if let Some(row) = state.store.service_by_id(&d.id).await? {
            applied
                .services
                .push(views::service_view(state, &row).await?);
        }
    }
    let label = manifest.pipeline.as_deref().unwrap_or("(unnamed)");
    state
        .audit(
            who.actor,
            "pipeline.apply",
            Some(label),
            quark_model::AuditOutcome::Ok,
            format!(
                "Applied pipeline {label}: {} jobs and {} services{}.",
                drafts.len(),
                service_drafts.len(),
                if replace {
                    ", replacing the earlier apply"
                } else {
                    ""
                }
            ),
        )
        .await;
    state.hub.changed("jobs", None, Some(&who.owner.username));
    state
        .hub
        .changed("services", None, Some(&who.owner.username));
    state.hub.changed("queue", None, None);
    state.hub.changed(
        "pipelines",
        manifest.pipeline.as_deref(),
        Some(&who.owner.username),
    );
    exposure::changed(state);
    for s in &old_services {
        ops::service_removed(state, s);
    }
    state.wake.jobs();
    state.wake.services();
    Ok(ApplyOutcome::Applied(Box::new(applied)))
}
