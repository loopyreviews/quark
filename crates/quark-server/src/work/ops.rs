//! Actions on jobs and services, shared by the API and seam (d): one code path whoever asks.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use quark_model::{AfterPolicy, ApiError, AuditOutcome, Job, JobState, Service, job::reason};
use quark_store::{Cancel, Desired, JobRow, PodKind, ServiceRow, Tx, UserRow};

use crate::audit::Actor;
use crate::error::AppError;
use crate::seams::{Acted, Action, Target, WorkloadEnded};
use crate::state::AppState;
use crate::work::submit::{self, Outcome, Submitter};
use crate::work::{logs, views};

/// Cancels a job: a queued one at once, a started one once the jobs controller has stopped its
/// pods. Cancelling a finished job changes nothing.
pub async fn cancel_job(state: &AppState, actor: &Actor, job: &JobRow) -> Result<JobRow, AppError> {
    let now = state.now();
    let message = format!("Cancelled by {}.", actor.name);
    match state.store.cancel_job(&job.id, &message, now).await? {
        Cancel::Cancelled => {
            state
                .store
                .add_event(&job.id, now, "cancelled", &message)
                .await?;
            state.seams.workload_ended(
                state,
                &WorkloadEnded {
                    id: job.id.clone(),
                    kind: PodKind::Job,
                    owner: job.owner.clone(),
                    name: job.spec.name.clone(),
                    pipeline: job.spec.pipeline.clone(),
                    state: JobState::Cancelled.as_str().into(),
                    reason: Some(reason::CANCELLED.into()),
                },
            );
        }
        Cancel::Requested => {
            state
                .store
                .add_event(
                    &job.id,
                    now,
                    "cancelling",
                    &format!("{message} Its pods are stopping."),
                )
                .await?;
        }
        Cancel::Finished => return Ok(job.clone()),
        Cancel::NotFound => return Err(ApiError::not_found("job").into()),
    }
    state
        .audit(
            actor,
            "job.cancel",
            Some(&job.id),
            AuditOutcome::Ok,
            format!("Cancelled job {} ({}).", job.spec.name, job.id),
        )
        .await;
    state.hub.changed("jobs", Some(&job.id), Some(&job.owner));
    state.hub.changed("queue", None, None);
    state.wake.jobs();
    state
        .store
        .job_by_id(&job.id)
        .await?
        .ok_or_else(|| ApiError::not_found("job").into())
}

/// Submits a job again with the same spec, as a new job.
///
/// A stage of a pipeline waits for the stages before it, and those may have been run again since
/// this job was submitted. The new job waits for the jobs that hold those stages now: retrying
/// what failed and then what waited for it would otherwise fail the second on the first's old
/// failure.
///
/// Running a stage again also retries the stages that failed waiting for any run of it, and
/// what waited for them in turn. A later success does not unblock a job tied to an older failure.
pub async fn retry_job(
    state: &AppState,
    who: &Submitter<'_>,
    job: &JobRow,
) -> Result<Job, AppError> {
    let waited = waited_in_vain(state, job).await?;
    let new = submit_again(state, who, job).await?;
    for d in &waited {
        // The stages before it as they are now: the job just made, or one made earlier in this
        // loop. Another stage it waits for may still be down, and then so would this be.
        let spec = spec_again(state, d).await?;
        let mut down = None;
        for after in &spec.after {
            if let Some(dep) = state.store.job_by_id(after).await?
                && did_not_succeed(&dep)
            {
                down = Some(dep);
                break;
            }
        }
        let outcome = match &down {
            Some(dep) => Err(format!(
                "it also waits for {} ({}), which did not succeed",
                dep.spec.name, dep.id
            )),
            None => submit_spec(state, who, d, spec)
                .await
                .map_err(|e| e.api().message.clone()),
        };
        match outcome {
            Ok(again) => {
                state
                    .store
                    .add_event(
                        &again.id,
                        state.now(),
                        "submitted",
                        &format!(
                            "Submitted again because {} ({}), which it waits for, was run again.",
                            new.spec.name, new.id
                        ),
                    )
                    .await?;
            }
            // The stage asked for runs again either way. What could not follow it says why
            // where its owner will look: on the job that is still down.
            Err(why) => {
                tracing::warn!(job = %d.id, after = %new.id, "a stage was not run again with the one it waited for: {why}");
                state
                    .store
                    .add_event(
                        &d.id,
                        state.now(),
                        "waiting",
                        &format!("Not run again with {} ({}): {why}.", new.spec.name, new.id),
                    )
                    .await?;
            }
        }
    }
    Ok(new)
}

/// Over without succeeding, or on its way there: a cancel that waits for the pods to stop.
fn did_not_succeed(job: &JobRow) -> bool {
    if job.state.is_terminal() {
        job.state != JobState::Succeeded
    } else {
        job.cancel
    }
}

/// Current jobs that failed waiting for this stage or will fail at the queue's next pass,
/// in the order they wait for each other. Each `after` names a particular run of a stage.
/// Only a failed or cancelled run, or a job already found to be waiting in vain, takes down
/// what waits for it. A job waiting for a viable run can stay where it is.
async fn waited_in_vain(state: &AppState, job: &JobRow) -> Result<Vec<JobRow>, AppError> {
    let Some(pipeline) = &job.spec.pipeline else {
        return Ok(Vec::new());
    };
    let current = state
        .store
        .current_pipeline_jobs(&job.user_id, pipeline)
        .await?;
    let unsuccessful: HashMap<_, _> = state
        .store
        .pipeline_jobs(&job.user_id, pipeline)
        .await?
        .into_iter()
        .filter(did_not_succeed)
        .map(|j| (j.id, j.spec.name))
        .collect();
    let mut lost = HashSet::from([&job.spec.name]);
    let mut retrying = HashSet::new();
    let mut out: Vec<JobRow> = Vec::new();
    loop {
        let before = out.len();
        for d in &current {
            // One on hold is its owner's to release: the queue leaves it be, and so does this.
            let down = (d.state == JobState::Queued && !d.held)
                || (d.state == JobState::Failed && d.reason == reason::DEPENDENCY_FAILED);
            if !down || d.spec.after_policy != AfterPolicy::Succeeded || lost.contains(&d.spec.name)
            {
                continue;
            }
            if d.spec.after.iter().any(|id| {
                retrying.contains(id)
                    || unsuccessful.get(id).is_some_and(|name| lost.contains(name))
            }) {
                lost.insert(&d.spec.name);
                retrying.insert(&d.id);
                out.push(d.clone());
            }
        }
        if out.len() == before {
            return Ok(out);
        }
    }
}

/// The spec to submit `job` again with: a stage waits for the jobs that hold the stages before
/// it now.
async fn spec_again(state: &AppState, job: &JobRow) -> Result<quark_model::JobSpec, AppError> {
    let mut spec = job.spec.clone();
    if let Some(pipeline) = &spec.pipeline {
        let current = state
            .store
            .current_pipeline_jobs(&job.user_id, pipeline)
            .await?;
        for after in spec.after.iter_mut() {
            let Some(waited) = state.store.job_by_id(after).await? else {
                continue;
            };
            if waited.user_id != job.user_id || waited.spec.pipeline.as_ref() != Some(pipeline) {
                continue;
            }
            if let Some(now) = current.iter().find(|c| c.spec.name == waited.spec.name) {
                *after = now.id.clone();
            }
        }
    }
    Ok(spec)
}

async fn submit_again(
    state: &AppState,
    who: &Submitter<'_>,
    job: &JobRow,
) -> Result<Job, AppError> {
    let spec = spec_again(state, job).await?;
    submit_spec(state, who, job, spec).await
}

/// Submits `spec` as the job that runs `job` again.
async fn submit_spec(
    state: &AppState,
    who: &Submitter<'_>,
    job: &JobRow,
    spec: quark_model::JobSpec,
) -> Result<Job, AppError> {
    match submit::submit_job(state, who, spec, false).await? {
        Outcome::Created(j) => {
            // A control that looked after the old run looks after this one: the page whose Start
            // began it has to be able to stop it. In a pipeline the stage already saw to that.
            state.store.controls_follow_job(&job.id, &j.id).await?;
            crate::exposure::announce(
                state,
                crate::exposure::CONTROLS_TOPIC,
                Some(&who.owner.username),
            );
            Ok(j)
        }
        Outcome::DryRun(_) => Err(AppError::internal(anyhow::anyhow!(
            "a retry answered like a dry run"
        ))),
    }
}

/// Deletes a finished job, its events and its archived logs. Its usage stays in the ledger.
pub async fn delete_job(state: &AppState, actor: &Actor, job: &JobRow) -> Result<(), AppError> {
    if !job.state.is_terminal() {
        return Err(ApiError::conflict(format!(
            "The job {} is {}; only finished jobs can be deleted.",
            job.id,
            job.state.as_str()
        ))
        .hint("Cancel it first, then delete it once it has stopped.")
        .into());
    }
    let waiting = state.store.queued_dependents(&job.id).await?;
    if !waiting.is_empty() {
        return Err(ApiError::conflict(format!(
            "Queued jobs wait for {}: {}.",
            job.id,
            waiting.join(", ")
        ))
        .hint("Cancel them or change their `after` first.")
        .into());
    }
    if !state.store.delete_job(&job.id).await? {
        return Err(ApiError::not_found("job").into());
    }
    logs::forget(state, &job.id).await;
    state
        .audit(
            actor,
            "job.delete",
            Some(&job.id),
            AuditOutcome::Ok,
            format!("Deleted job {} ({}).", job.spec.name, job.id),
        )
        .await;
    state.hub.changed("jobs", Some(&job.id), Some(&job.owner));
    Ok(())
}

/// Inside a transaction: cancels a job and marks it to be deleted once it has stopped. A queued
/// job goes at once.
pub async fn remove_job_in(
    tx: &mut Tx,
    job: &JobRow,
    message: &str,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    match tx.cancel_job(&job.id, message, now).await? {
        Cancel::Cancelled => {
            tx.delete_job(&job.id).await?;
        }
        Cancel::Requested | Cancel::Finished => tx.discard_job_when_done(&job.id).await?,
        Cancel::NotFound => {}
    }
    Ok(())
}

/// What to do to a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

fn past(action: ServiceAction) -> &'static str {
    match action {
        ServiceAction::Start => "Started",
        ServiceAction::Stop => "Stopped",
        ServiceAction::Restart => "Restarted",
    }
}

/// Starts, stops or restarts a service.
pub async fn service_action(
    state: &AppState,
    actor: &Actor,
    svc: &ServiceRow,
    action: ServiceAction,
) -> Result<ServiceRow, AppError> {
    let now = state.now();
    let (desired, restart, verb) = match action {
        ServiceAction::Start => (Desired::Running, false, "start"),
        ServiceAction::Stop => (Desired::Stopped, false, "stop"),
        ServiceAction::Restart => (Desired::Running, true, "restart"),
    };
    if desired == Desired::Running
        && !svc.spec.persistent
        && svc.expires_at.is_some_and(|t| t <= now)
    {
        return Err(ApiError::conflict(format!(
            "The service {} has expired, so it cannot {verb}.",
            svc.spec.name
        ))
        .hint("Extend it first with PATCH and `extend`, then start it.")
        .into());
    }
    if !state
        .store
        .set_service_desired(&svc.id, desired, restart, now)
        .await?
    {
        return Err(ApiError::not_found("service").into());
    }
    let message = match action {
        ServiceAction::Start => format!("Started by {}.", actor.name),
        ServiceAction::Stop => format!("Stopped by {}.", actor.name),
        ServiceAction::Restart => format!(
            "Restarted by {}; its replicas are replaced one at a time.",
            actor.name
        ),
    };
    state.store.add_event(&svc.id, now, verb, &message).await?;
    state
        .audit(
            actor,
            &format!("service.{verb}"),
            Some(&svc.id),
            AuditOutcome::Ok,
            format!("{} service {} ({}).", past(action), svc.spec.name, svc.id),
        )
        .await;
    state
        .hub
        .changed("services", Some(&svc.id), Some(&svc.owner));
    state.wake.services();
    state
        .store
        .service_by_id(&svc.id)
        .await?
        .ok_or_else(|| ApiError::not_found("service").into())
}

/// Deletes a service: its replicas stop, its hostnames go, the record is kept as deleted.
pub async fn delete_service(
    state: &AppState,
    actor: &Actor,
    svc: &ServiceRow,
) -> Result<(), AppError> {
    let now = state.now();
    if !state.store.delete_service(&svc.id, now).await? {
        return Err(ApiError::not_found("service").into());
    }
    state
        .store
        .add_event(
            &svc.id,
            now,
            "deleted",
            &format!("Deleted by {}.", actor.name),
        )
        .await?;
    state
        .audit(
            actor,
            "service.delete",
            Some(&svc.id),
            AuditOutcome::Ok,
            format!("Deleted service {} ({}).", svc.spec.name, svc.id),
        )
        .await;
    service_removed(state, svc);
    Ok(())
}

/// Announces a removed service, and removes its cluster objects once its pods are stopping.
pub fn service_removed(state: &AppState, svc: &ServiceRow) {
    state
        .hub
        .changed("services", Some(&svc.id), Some(&svc.owner));
    crate::work::exposure::changed(state);
    state.seams.workload_ended(
        state,
        &WorkloadEnded {
            id: svc.id.clone(),
            kind: PodKind::Service,
            owner: svc.owner.clone(),
            name: svc.spec.name.clone(),
            pipeline: svc.spec.pipeline.clone(),
            state: "deleted".into(),
            reason: None,
        },
    );
    state.wake.services();
    let (state, svc) = (state.clone(), svc.clone());
    tokio::spawn(async move {
        crate::control::services::remove_cluster_objects(&state, &svc).await;
    });
}

/// Cancels and removes everything a user runs, for deleting the user.
pub async fn remove_user_work(
    state: &AppState,
    actor: &Actor,
    user: &UserRow,
) -> Result<(), AppError> {
    let now = state.now();
    let jobs = state.store.unfinished_jobs_of(&user.id).await?;
    let services = state.store.live_services_of(&user.id).await?;
    let mut tx = state.store.begin().await?;
    for j in &jobs {
        remove_job_in(
            &mut tx,
            j,
            &format!("Cancelled because {} removed the account.", actor.name),
            now,
        )
        .await?;
    }
    for s in &services {
        tx.delete_service(&s.id, now).await?;
    }
    tx.commit().await?;
    for s in &services {
        service_removed(state, s);
    }
    state.hub.changed("jobs", None, Some(&user.username));
    state.hub.changed("queue", None, None);
    state.wake.jobs();
    Ok(())
}

/// Seam (d).
pub async fn act(
    state: &AppState,
    actor: &Actor,
    target: Target,
    action: Action,
) -> Result<Acted, AppError> {
    match target {
        Target::Job(id) => {
            let job = state
                .store
                .job_by_id(&id)
                .await?
                .ok_or_else(|| AppError::from(ApiError::not_found("job")))?;
            let owner = state
                .store
                .user_by_id(&job.user_id)
                .await?
                .ok_or_else(|| AppError::from(ApiError::not_found("job owner")))?;
            let who = Submitter {
                actor,
                owner: &owner,
                admin: false,
            };
            let job = match action {
                Action::Stop | Action::Cancel => {
                    views::job_view(state, &cancel_job(state, actor, &job).await?, true).await?
                }
                Action::Start if job.state.is_terminal() => retry_job(state, &who, &job).await?,
                Action::Start => views::job_view(state, &job, true).await?,
                Action::Restart => {
                    // As it is after the cancel: what waited for it is run again with it only
                    // once it is known not to have succeeded.
                    let job = if job.state.is_terminal() {
                        job
                    } else {
                        cancel_job(state, actor, &job).await?
                    };
                    retry_job(state, &who, &job).await?
                }
            };
            Ok(Acted::Job(Box::new(job)))
        }
        Target::Service(id) => {
            let svc = state
                .store
                .service_by_id(&id)
                .await?
                .filter(|s| s.deleted_at.is_none())
                .ok_or_else(|| AppError::from(ApiError::not_found("service")))?;
            let a = match action {
                Action::Start => ServiceAction::Start,
                Action::Stop | Action::Cancel => ServiceAction::Stop,
                Action::Restart => ServiceAction::Restart,
            };
            let row = service_action(state, actor, &svc, a).await?;
            let s: Service = views::service_view(state, &row).await?;
            Ok(Acted::Service(Box::new(s)))
        }
    }
}
