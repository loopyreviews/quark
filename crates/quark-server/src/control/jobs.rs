//! The jobs controller: moves each started job through its life from what its pods do.
//!
//! - All workers running: `running`, with `started_at` and the deadline.
//! - All workers exited 0: `succeeded`.
//! - A worker failed: the others stop, then the job retries (back to `queued`, keeping its place
//!   by its original submission time) while it has retries, or fails with a classified reason:
//!   `exit_code`, `out_of_memory`, `image_pull` or `unschedulable`.
//! - Its deadline passed: `timed_out`.
//! - Cancelled: its pods stop, then `cancelled` (or `succeeded`, if every worker had already
//!   succeeded when the cancel arrived).
//! - A pod or its node was lost: back to `queued` as `node_lost` without spending a retry, up to
//!   [`INFRA_RETRIES`] times, then `cluster_error`.
//!
//! Every transition is guarded by the attempt it judged, so a pass working from an old view
//! changes nothing. Pods of ended attempts are stopped (log archived, then deleted) promptly.

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use quark_kube::{ContainerState, PodObservation};
use quark_model::{JobState, job::reason};
use quark_store::{Ending, JobRow, PodKind, PodRow, Requeue};

use super::pods::{self, Observed};
use super::scheduler::ended;
use crate::state::AppState;

/// How many times in a row a job may lose its pods to the infrastructure before it fails.
pub const INFRA_RETRIES: u32 = 3;
/// How long a pod may wait for its image, or for a node, before the job fails.
pub const STUCK_AFTER: Duration = Duration::from_secs(5 * 60);

/// What one worker is doing.
#[derive(Clone, Debug, PartialEq)]
enum Worker {
    /// Not created or not started yet.
    Pending,
    Running(DateTime<Utc>),
    Succeeded,
    Failed {
        exit_code: i32,
        oom: bool,
    },
    /// The cluster ended it at its deadline.
    Deadline,
    /// Its pod or node is gone.
    Lost(String),
    /// Stuck for longer than [`STUCK_AFTER`]: the reason code and a sentence.
    Stuck(&'static str, String),
}

/// One pass.
pub async fn pass(state: &AppState) -> anyhow::Result<()> {
    let observed = pods::observe(state).await?;
    let rows = state.store.all_pods().await?;
    let jobs = state.store.unfinished_jobs().await?;
    let live_nodes: HashSet<String> = state
        .store
        .nodes()
        .await?
        .into_iter()
        .filter(|n| n.gone_at.is_none())
        .map(|n| n.name)
        .collect();
    let now = state.now();

    // Pods of attempts that already ended: finish stopping them.
    for row in rows
        .iter()
        .filter(|r| r.kind == PodKind::Job && r.ended_at.is_some())
    {
        if let Err(e) = pods::stop(state, row, observed.get(&row.name), now).await {
            tracing::debug!(pod = %row.name, error = %format!("{e:#}"), "cannot stop a pod yet");
        }
    }

    for job in jobs.iter().filter(|j| j.state.is_active()) {
        let mine: Vec<&PodRow> = rows
            .iter()
            .filter(|r| r.workload_id == job.id && r.ended_at.is_none())
            .collect();
        if let Err(e) = reconcile(state, job, &mine, &observed, &live_nodes, now).await {
            tracing::warn!(job = %job.id, error = %format!("{e:#}"), "cannot reconcile a job yet");
        }
    }

    // Pods nobody tracks.
    let known: HashSet<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    for obs in observed.pods.values() {
        if !known.contains(obs.name.as_str()) {
            pods::remove_orphan(state, obs).await;
        }
    }
    Ok(())
}

async fn reconcile(
    state: &AppState,
    job: &JobRow,
    rows: &[&PodRow],
    observed: &Observed,
    live_nodes: &HashSet<String>,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let mut workers = Vec::with_capacity(rows.len());
    for row in rows {
        let obs = observed.get(&row.name);
        if let Some(obs) = obs
            && (row.uid.as_deref() != Some(obs.uid.as_str()) || row.ready != obs.ready)
        {
            state
                .store
                .observe_pod(&row.name, &obs.uid, obs.ready)
                .await?;
        }
        let w = classify(state, row, obs, live_nodes, now).await?;
        workers.push((row, w));
    }

    let all = |f: fn(&Worker) -> bool| {
        workers.len() as u32 == job.spec.workers && workers.iter().all(|(_, w)| f(w))
    };

    if job.cancel {
        if all(|w| *w == Worker::Succeeded) {
            return finish(state, job, rows, observed, succeeded(job), now).await;
        }
        // Stop first, then record the cancellation, so `cancelled` means nothing runs.
        for row in rows {
            pods::stop(state, row, observed.get(&row.name), now).await?;
        }
        let message = if job.message.is_empty() {
            "The job was cancelled.".to_string()
        } else {
            job.message.clone()
        };
        let ending = Ending {
            state: JobState::Cancelled,
            reason: reason::CANCELLED.into(),
            message,
            exit_code: None,
        };
        return finish(state, job, &[], observed, ending, now).await;
    }

    if let Some((row, Worker::Lost(why))) =
        workers.iter().find(|(_, w)| matches!(w, Worker::Lost(_)))
    {
        let message = format!("Worker {} {why}", row.index);
        if job.infra_retries < INFRA_RETRIES {
            return requeue(
                state,
                job,
                rows,
                observed,
                Requeue::Infrastructure,
                reason::NODE_LOST,
                &format!("{message} It waits to run again."),
                None,
                now,
            )
            .await;
        }
        let ending = Ending {
            state: JobState::Failed,
            reason: reason::CLUSTER_ERROR.into(),
            message: format!(
                "{message} The job lost its pods {} times, so Quark stopped trying.",
                INFRA_RETRIES + 1
            ),
            exit_code: None,
        };
        return finish(state, job, rows, observed, ending, now).await;
    }

    if let Some((code, message, exit_code, retryable)) =
        workers.iter().find_map(|(row, w)| failure(row, w))
    {
        if retryable && job.retries_left > 0 {
            let left = job.retries_left - 1;
            let message = format!(
                "{message} Retrying; {left} {} left.",
                if left == 1 { "retry" } else { "retries" }
            );
            return requeue(
                state,
                job,
                rows,
                observed,
                Requeue::Retry,
                code,
                &message,
                exit_code,
                now,
            )
            .await;
        }
        let ending = Ending {
            state: JobState::Failed,
            reason: code.into(),
            message,
            exit_code,
        };
        return finish(state, job, rows, observed, ending, now).await;
    }

    let past_deadline = job.state == JobState::Running && job.deadline_at.is_some_and(|d| d <= now);
    if past_deadline || workers.iter().any(|(_, w)| *w == Worker::Deadline) {
        let ending = Ending {
            state: JobState::TimedOut,
            reason: reason::DEADLINE.into(),
            message: format!(
                "The job ran for its maximum runtime of {} and was stopped.",
                job.max_runtime
            ),
            exit_code: None,
        };
        return finish(state, job, rows, observed, ending, now).await;
    }

    if all(|w| *w == Worker::Succeeded) {
        return finish(state, job, rows, observed, succeeded(job), now).await;
    }

    if job.state == JobState::Starting
        && all(|w| matches!(w, Worker::Running(_) | Worker::Succeeded))
    {
        let started = workers
            .iter()
            .filter_map(|(_, w)| match w {
                Worker::Running(t) => Some(*t),
                _ => None,
            })
            .max()
            .unwrap_or(now);
        let secs = i64::try_from(job.max_runtime.secs()).unwrap_or(i64::MAX / 1000);
        let deadline = started
            .checked_add_signed(TimeDelta::try_seconds(secs).unwrap_or(TimeDelta::MAX))
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        if state
            .store
            .mark_job_running(&job.id, job.attempt, started, deadline)
            .await?
        {
            state
                .store
                .add_event(&job.id, now, "running", "All workers are running.")
                .await?;
            state.hub.changed("jobs", Some(&job.id), Some(&job.owner));
            state.hub.changed("queue", None, None);
        }
    }
    Ok(())
}

/// A failed or stuck worker's reason code, message, exit code, and whether a retry may help.
fn failure(row: &PodRow, w: &Worker) -> Option<(&'static str, String, Option<i32>, bool)> {
    match w {
        Worker::Failed {
            exit_code,
            oom: true,
        } => Some((
            reason::OUT_OF_MEMORY,
            format!(
                "Worker {} ran out of memory: it used more than its {} limit.",
                row.index, row.resources.memory
            ),
            Some(*exit_code),
            true,
        )),
        Worker::Failed { exit_code, .. } => Some((
            reason::EXIT_CODE,
            format!("Worker {} exited with code {exit_code}.", row.index),
            Some(*exit_code),
            true,
        )),
        // Waiting longer will not make an image appear or a node fit.
        Worker::Stuck(code, message) => Some((*code, message.clone(), None, false)),
        _ => None,
    }
}

fn succeeded(job: &JobRow) -> Ending {
    Ending {
        state: JobState::Succeeded,
        reason: String::new(),
        message: if job.spec.workers > 1 {
            format!("All {} workers exited with code 0.", job.spec.workers)
        } else {
            "The job exited with code 0.".into()
        },
        exit_code: Some(0),
    }
}

async fn classify(
    state: &AppState,
    row: &PodRow,
    obs: Option<&PodObservation>,
    live_nodes: &HashSet<String>,
    now: DateTime<Utc>,
) -> anyhow::Result<Worker> {
    let Some(obs) = obs else {
        if row.uid.is_some() {
            return Ok(Worker::Lost("lost its pod.".into()));
        }
        if !live_nodes.contains(&row.node) {
            return Ok(Worker::Lost(format!(
                "was placed on {}, which left the cluster.",
                row.node
            )));
        }
        return Ok(Worker::Pending);
    };
    if let Some(node) = &obs.node
        && !live_nodes.contains(node)
        && !matches!(obs.state, ContainerState::Terminated { .. })
    {
        return Ok(Worker::Lost(format!("lost its node {node}.")));
    }
    let stuck = match (&obs.state, &obs.unschedulable) {
        (ContainerState::Waiting { .. }, _) => {
            pods::pull_trouble(obs).map(|m| (reason::IMAGE_PULL, m))
        }
        (ContainerState::Unknown, Some(m)) => Some((reason::UNSCHEDULABLE, m.clone())),
        _ => None,
    };
    match (&stuck, row.waiting_since) {
        (Some(_), None) => state.store.pod_waiting(&row.name, Some(now)).await?,
        (None, Some(_)) => state.store.pod_waiting(&row.name, None).await?,
        _ => {}
    }
    Ok(match &obs.state {
        ContainerState::Terminated { exit_code: 0, .. } => Worker::Succeeded,
        ContainerState::Terminated { .. } if obs.reason.as_deref() == Some("DeadlineExceeded") => {
            Worker::Deadline
        }
        ContainerState::Terminated {
            exit_code, reason, ..
        } => Worker::Failed {
            exit_code: *exit_code,
            oom: reason == "OOMKilled",
        },
        ContainerState::Running { since } => {
            Worker::Running(since.or(obs.started_at).unwrap_or(now))
        }
        _ if obs.reason.as_deref() == Some("DeadlineExceeded") => Worker::Deadline,
        _ if obs.phase == "Failed" => Worker::Lost(format!(
            "was evicted by the cluster ({}).",
            obs.reason.as_deref().unwrap_or("no reason given")
        )),
        _ => match (stuck, row.waiting_since) {
            (Some((code, m)), Some(since))
                if now - since >= TimeDelta::from_std(STUCK_AFTER).unwrap_or(TimeDelta::MAX) =>
            {
                let what = if code == reason::IMAGE_PULL {
                    format!(
                        "could not pull its image {} for 5 minutes: {m}",
                        row_image(state, row).await
                    )
                } else {
                    format!("could not be placed for 5 minutes: {m}")
                };
                Worker::Stuck(code, format!("Worker {} {what}.", row.index))
            }
            _ => Worker::Pending,
        },
    })
}

async fn row_image(state: &AppState, row: &PodRow) -> String {
    match state.store.job_by_id(&row.workload_id).await {
        Ok(Some(j)) => j.image,
        _ => String::from("(unknown)"),
    }
}

/// Moves the job back to the queue, then stops its pods.
#[allow(clippy::too_many_arguments)]
async fn requeue(
    state: &AppState,
    job: &JobRow,
    rows: &[&PodRow],
    observed: &Observed,
    kind: Requeue,
    code: &str,
    message: &str,
    exit_code: Option<i32>,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    if !state
        .store
        .requeue_job(
            &job.id,
            job.attempt,
            &quark_store::Back {
                kind,
                reason: code,
                message,
                exit_code,
            },
            now,
        )
        .await?
    {
        return Ok(());
    }
    state
        .store
        .add_event(&job.id, now, "requeued", message)
        .await?;
    state.hub.changed("jobs", Some(&job.id), Some(&job.owner));
    state.hub.changed("queue", None, None);
    for row in rows {
        pods::stop(state, row, observed.get(&row.name), now).await?;
    }
    state.wake.room();
    Ok(())
}

/// Finishes the job, then stops its pods.
async fn finish(
    state: &AppState,
    job: &JobRow,
    rows: &[&PodRow],
    observed: &Observed,
    ending: Ending,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    if !state
        .store
        .finish_job(
            &job.id,
            &[JobState::Starting, JobState::Running],
            Some(job.attempt),
            &ending,
            now,
        )
        .await?
    {
        return Ok(());
    }
    state
        .store
        .add_event(&job.id, now, ending.state.as_str(), &ending.message)
        .await?;
    for row in rows {
        if let Err(e) = pods::stop(state, row, observed.get(&row.name), now).await {
            tracing::debug!(pod = %row.name, error = %format!("{e:#}"), "cannot stop a pod yet; the next pass will");
        }
    }
    if job.spec.workers > 1 {
        let ns = quark_model::ids::user_namespace(&job.owner);
        let _ = state.cluster.delete_service(&ns, &job.id).await;
    }
    if !job.spec.secrets.is_empty() {
        let ns = quark_model::ids::user_namespace(&job.owner);
        let _ = state
            .cluster
            .delete_secret(&ns, &crate::work::podplan::secret_name(&job.id))
            .await;
    }
    ended(state, job, &ending);
    Ok(())
}
