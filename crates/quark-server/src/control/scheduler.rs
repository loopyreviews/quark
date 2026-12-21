//! The scheduler: plans the queue with `quark-sched` and starts what the plan admits.
//!
//! Starting is two repeatable steps. First, under the admission lock and against the snapshot the
//! plan was made from, a guarded update moves the job from `queued` to `starting` with its
//! placement and one pod row per worker. Then, outside the lock, [`start_pods`] makes what the pods
//! need and creates them under names fixed by the rows. A job found `starting` with pods that were
//! never created (the server stopped between the steps, or the cluster was down) gets them created
//! on the next pass.

use std::collections::HashMap;

use quark_kube::ClusterError;
use quark_model::{JobState, ids, job::reason};
use quark_sched::Plan;
use quark_store::{Ending, JobRow, NewPod, PodKind, PodRow, Requeue, Wait};

use super::pods;
use crate::seams::WorkloadEnded;
use crate::state::AppState;
use crate::work::podplan::{self, PrepareError};
use crate::work::snapshot::{self, World};

/// One pass: plan, then create the pods of every job that is starting.
pub async fn pass(state: &AppState) -> anyhow::Result<()> {
    let _timer = crate::observability::scheduler_pass(state);
    let admitted = {
        let _admission = state.admission.lock().await;
        let world = snapshot::world(state).await?;
        let plan = quark_sched::plan(&world.snap);
        apply(state, &world, plan).await?
    };
    if admitted {
        state.wake.jobs.notify_one();
    }
    start_pending(state).await
}

/// Writes a plan's decisions. True if anything was admitted.
async fn apply(state: &AppState, world: &World, plan: Plan) -> anyhow::Result<bool> {
    let now = world.snap.now;
    let jobs: HashMap<&str, &JobRow> = world.jobs.iter().map(|j| (j.id.as_str(), j)).collect();

    // Victims stop before anything starts in their place. If a stop fails, start nothing: the
    // next pass plans again from what is really running.
    let mut stopped_all = true;
    for id in &plan.preempt {
        let Some(job) = jobs.get(id.as_str()) else {
            continue;
        };
        let moved = state
            .store
            .requeue_job(
                id,
                job.attempt,
                &quark_store::Back {
                    kind: Requeue::Preempted,
                    reason: reason::PREEMPTED,
                    message: "It was stopped for a more urgent job and waits to run again.",
                    exit_code: None,
                },
                now,
            )
            .await?;
        if !moved {
            stopped_all = false;
            continue;
        }
        state
            .store
            .add_event(
                id,
                now,
                "preempted",
                "Stopped for a more urgent job; queued again.",
            )
            .await?;
        state.hub.changed("jobs", Some(id), Some(&job.owner));
        if let Err(e) = stop_workload_pods(state, id).await {
            tracing::warn!(job = %id, error = %format!("{e:#}"), "cannot stop a preempted job's pods yet");
            stopped_all = false;
        }
    }

    let mut admitted = false;
    if stopped_all {
        for start in &plan.start {
            let Some(job) = jobs.get(start.id.as_str()) else {
                continue;
            };
            let attempt = job.attempt + 1;
            let workers = start.nodes.len().max(1) as f64;
            let per_pod = start.reservation.rate.0 / workers;
            let deadline = podplan::projected_deadline(now, job.max_runtime);
            let pod_rows: Vec<NewPod> = start
                .nodes
                .iter()
                .enumerate()
                .map(|(i, node)| NewPod {
                    name: format!("{}-{attempt}-{i}", job.id),
                    workload_id: job.id.clone(),
                    kind: PodKind::Job,
                    user_id: job.user_id.clone(),
                    namespace: ids::user_namespace(&job.owner),
                    generation: attempt,
                    index: i as u32,
                    node: node.clone(),
                    resources: job.spec.resources,
                    cu_rate: per_pod,
                    priority: job.spec.priority,
                    preemptible: job.spec.preemptible,
                    admitted_at: now,
                    deadline_at: deadline,
                })
                .collect();
            if state
                .store
                .admit_job(
                    &job.id,
                    &start.nodes,
                    start.reservation.rate.0,
                    &pod_rows,
                    now,
                )
                .await?
            {
                admitted = true;
                let nodes = start.nodes.join(", ");
                state
                    .store
                    .add_event(
                        &job.id,
                        now,
                        "admitted",
                        &format!("Admitted as attempt {attempt} on {nodes}."),
                    )
                    .await?;
                state.hub.changed("jobs", Some(&job.id), Some(&job.owner));
            }
        }
    }

    for f in &plan.fail {
        let Some(job) = jobs.get(f.id.as_str()) else {
            continue;
        };
        let ending = Ending {
            state: JobState::Failed,
            reason: f.reason.to_string(),
            message: f.message.clone(),
            exit_code: None,
        };
        if state
            .store
            .finish_job(&f.id, &[JobState::Queued], None, &ending, now)
            .await?
        {
            state
                .store
                .add_event(&f.id, now, "failed", &f.message)
                .await?;
            ended(state, job, &ending);
        }
    }

    let waits: Vec<Wait> = plan
        .waiting
        .iter()
        .map(|w| Wait {
            id: w.id.clone(),
            reason: w.reason.to_string(),
            message: w.message.clone(),
            position: w.queue.position,
            waiting_on: w.queue.waiting_on.clone(),
            estimated_start: w.queue.estimated_start,
        })
        .collect();
    state.store.record_waits(&waits).await?;
    if !waits.is_empty() || admitted || !plan.fail.is_empty() {
        state.hub.changed("queue", None, None);
    }
    Ok(admitted)
}

/// Announces that a job ended: the hub, the callbacks, and the controllers that care.
pub fn ended(state: &AppState, job: &JobRow, ending: &Ending) {
    state.hub.changed("jobs", Some(&job.id), Some(&job.owner));
    state.hub.changed("queue", None, None);
    state.seams.workload_ended(
        state,
        &WorkloadEnded {
            id: job.id.clone(),
            kind: PodKind::Job,
            owner: job.owner.clone(),
            name: job.spec.name.clone(),
            pipeline: job.spec.pipeline.clone(),
            state: ending.state.as_str().to_string(),
            reason: Some(ending.reason.clone()),
        },
    );
    state.wake.room();
}

/// Stops every pod of a workload whose rows have been ended.
async fn stop_workload_pods(state: &AppState, id: &str) -> anyhow::Result<()> {
    let observed = pods::observe(state).await?;
    let now = state.now();
    for row in state.store.pods_of(id).await? {
        pods::stop(state, &row, observed.get(&row.name), now).await?;
    }
    Ok(())
}

/// Creates the pods of every starting job whose pods have not been seen yet.
async fn start_pending(state: &AppState) -> anyhow::Result<()> {
    let jobs = state.store.unfinished_jobs().await?;
    let rows = state.store.all_pods().await?;
    let mut unavailable = None;
    for job in jobs
        .iter()
        .filter(|j| j.state == JobState::Starting && !j.cancel)
    {
        let mine: Vec<&PodRow> = rows
            .iter()
            .filter(|r| r.workload_id == job.id && r.ended_at.is_none() && r.uid.is_none())
            .collect();
        if mine.is_empty() {
            continue;
        }
        match start_pods(state, job, &mine).await {
            Ok(()) => {}
            Err(PrepareError::Cluster(ClusterError::Unavailable(m))) => {
                unavailable = Some(m);
                break;
            }
            Err(PrepareError::Cluster(e)) => {
                fail_start(
                    state,
                    job,
                    &format!("The cluster refused the job's pods: {e}"),
                )
                .await?;
            }
            Err(PrepareError::Missing(m)) => fail_start(state, job, &m).await?,
            Err(PrepareError::Other(e)) => return Err(e),
        }
    }
    match unavailable {
        Some(m) => anyhow::bail!("the cluster is unavailable: {m}"),
        None => Ok(()),
    }
}

/// Makes what a job's pods need and creates them.
async fn start_pods(state: &AppState, job: &JobRow, rows: &[&PodRow]) -> Result<(), PrepareError> {
    let Some(owner) = state.store.user_by_id(&job.user_id).await? else {
        return Err(PrepareError::Missing(
            "The job's owner no longer exists.".into(),
        ));
    };
    let image = job
        .spec
        .image
        .as_deref()
        .map(|written| (written, job.image.as_str()));
    let prepared = podplan::prepare(
        state,
        &owner,
        &job.id,
        image,
        &job.spec.secrets,
        if job.spec.runtime == quark_model::Runtime::Container {
            &job.spec.volumes
        } else {
            &[]
        },
    )
    .await?;
    if job.spec.workers > 1 {
        let selector = std::collections::BTreeMap::from([(
            quark_model::labels::ID.to_string(),
            job.id.clone(),
        )]);
        state
            .cluster
            .apply_service(
                &ids::user_namespace(&owner.username),
                &job.id,
                &selector,
                podplan::RENDEZVOUS_PORT,
                true,
            )
            .await?;
    }
    let nodes = state.store.nodes().await?;
    for row in rows {
        let host = nodes
            .iter()
            .find(|n| n.name == row.node)
            .and_then(|n| n.labels.get("kubernetes.io/hostname").cloned())
            .unwrap_or_else(|| row.node.clone());
        let plan = podplan::job_pod(state, job, row, host, &prepared);
        // The row's uid is left for the jobs controller to record from what it lists, so a pod
        // made after its list is never mistaken for a lost one.
        // Creating the same plan again succeeds without change, so a pass may repeat this.
        match state.cluster.create_pod(&plan).await {
            Ok(_) => {}
            // A pod of this name with another plan: leave it; the jobs controller judges it by
            // what it does.
            Err(ClusterError::AlreadyExists(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Once per attempt, however many passes it took to see the pods.
    let events = state.store.workload_events(&job.id).await?;
    if events.last().is_none_or(|e| e.kind != "starting") {
        state
            .store
            .add_event(&job.id, state.now(), "starting", "Its pods were created.")
            .await
            .map_err(anyhow::Error::from)?;
    }
    Ok(())
}

/// Fails a starting job that cannot be started, and stops what it had.
async fn fail_start(state: &AppState, job: &JobRow, message: &str) -> anyhow::Result<()> {
    let now = state.now();
    let ending = Ending {
        state: JobState::Failed,
        reason: reason::CLUSTER_ERROR.into(),
        message: message.to_string(),
        exit_code: None,
    };
    if state
        .store
        .finish_job(
            &job.id,
            &[JobState::Starting],
            Some(job.attempt),
            &ending,
            now,
        )
        .await?
    {
        state
            .store
            .add_event(&job.id, now, "failed", message)
            .await?;
        ended(state, job, &ending);
        if let Err(e) = stop_workload_pods(state, &job.id).await {
            tracing::warn!(job = %job.id, error = %format!("{e:#}"), "cannot stop a failed job's pods yet");
        }
    }
    Ok(())
}
