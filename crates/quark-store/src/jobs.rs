//! Jobs, their dependencies, and every change of state, each guarded in SQL by the state it
//! leaves so two controllers, or a controller and a handler, can never both make it.

use chrono::{DateTime, Utc};
use quark_model::{CuInfo, DurationSecs, Job, JobSpec, JobState, Priority, QueueInfo, job::reason};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::macros::{reads, writes};
use crate::pods::{NewPod, insert as insert_pod_rows};
use crate::{Result, StoreError, dt, from_json, ms, opt_dt, to_json};

/// A job as stored, with its owner's username.
#[derive(Clone, Debug, PartialEq)]
pub struct JobRow {
    pub id: String,
    pub user_id: String,
    pub owner: String,
    /// The spec with defaults filled in and `after` resolved to ids.
    pub spec: JobSpec,
    pub state: JobState,
    pub reason: String,
    pub message: String,
    pub held: bool,
    pub cu_rate: f64,
    pub cu_used: f64,
    pub cu_settled: bool,
    pub max_runtime: DurationSecs,
    /// The reference the cluster pulls.
    pub image: String,
    pub attempt: u32,
    pub retries_left: u32,
    pub infra_retries: u32,
    pub exit_code: Option<i32>,
    /// The node of each worker of the current attempt, by index.
    pub placement: Vec<String>,
    pub submitted_at: DateTime<Utc>,
    pub admitted_at: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub deadline_at: Option<DateTime<Utc>>,
    pub cancel: bool,
    pub discard: bool,
    pub queue_position: Option<u32>,
    pub waiting_on: Vec<String>,
    pub estimated_start: Option<DateTime<Utc>>,
    /// The version of the owner's profile picture, when they have one.
    pub owner_avatar: Option<String>,
}

impl JobRow {
    /// The wire form. `used` is the compute units used so far (settled, or summed from the
    /// ledger by the caller); `reserved` what is still set aside.
    pub fn to_job(&self, used: f64, reserved: f64) -> Job {
        let queue = (self.state == JobState::Queued)
            .then(|| {
                self.queue_position.map(|position| QueueInfo {
                    position,
                    waiting_on: self.waiting_on.clone(),
                    estimated_start: self.estimated_start,
                })
            })
            .flatten();
        Job {
            id: self.id.clone(),
            owner: self.owner.clone(),
            owner_avatar_url: self
                .owner_avatar
                .as_deref()
                .map(|v| quark_model::avatar_url(&self.owner, v)),
            spec: self.spec.clone(),
            state: self.state,
            reason: (!self.reason.is_empty()).then(|| self.reason.clone()),
            message: (!self.message.is_empty()).then(|| self.message.clone()),
            held: self.held,
            queue,
            cu: CuInfo {
                rate: quark_model::Cu(self.cu_rate),
                reserved: quark_model::Cu(reserved),
                used: quark_model::Cu(used),
            },
            max_runtime: self.max_runtime,
            image: (!self.image.is_empty()).then(|| self.image.clone()),
            attempt: self.attempt,
            exit_code: self.exit_code,
            nodes: self.placement.clone(),
            submitted_at: self.submitted_at,
            admitted_at: self.admitted_at,
            started_at: self.started_at,
            finished_at: self.finished_at,
            url: None,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_terminal()
    }
}

/// A job to insert.
#[derive(Clone, Debug)]
pub struct NewJob {
    pub id: String,
    pub user_id: String,
    pub spec: JobSpec,
    pub max_runtime: DurationSecs,
    pub retries: u32,
    pub image: String,
    pub cu_rate: f64,
    pub submitted_at: DateTime<Utc>,
}

pub(crate) const JOB_COLUMNS: &str = "j.id, j.user_id, u.username, j.spec, j.state, j.reason, \
    j.message, j.held, j.cu_rate, j.cu_used, j.cu_settled, j.max_runtime, j.image, j.attempt, \
    j.retries_left, j.infra_retries, j.exit_code, j.placement, j.submitted_at, j.admitted_at, \
    j.started_at, j.finished_at, j.deadline_at, j.cancel, j.discard, j.queue_position, \
    j.waiting_on, j.estimated_start, (SELECT a.version FROM avatars a WHERE a.user_id = u.id)";

const FROM: &str = "FROM jobs j JOIN users u ON u.id = j.user_id";

fn state_of(s: &str) -> Result<JobState> {
    s.parse()
        .map_err(|e: String| StoreError::Corrupt(format!("job state: {e}")))
}

pub(crate) fn job_from_row(r: &SqliteRow) -> Result<JobRow> {
    let spec: String = r.try_get(3)?;
    let state: String = r.try_get(4)?;
    let placement: String = r.try_get(17)?;
    let waiting_on: String = r.try_get(26)?;
    Ok(JobRow {
        id: r.try_get(0)?,
        user_id: r.try_get(1)?,
        owner: r.try_get(2)?,
        spec: from_json("job spec", &spec)?,
        state: state_of(&state)?,
        reason: r.try_get(5)?,
        message: r.try_get(6)?,
        held: r.try_get(7)?,
        cu_rate: r.try_get(8)?,
        cu_used: r.try_get(9)?,
        cu_settled: r.try_get(10)?,
        max_runtime: DurationSecs(r.try_get::<i64, _>(11)?.max(0) as u64),
        image: r.try_get(12)?,
        attempt: r.try_get::<i64, _>(13)?.max(0) as u32,
        retries_left: r.try_get::<i64, _>(14)?.max(0) as u32,
        infra_retries: r.try_get::<i64, _>(15)?.max(0) as u32,
        exit_code: r.try_get::<Option<i64>, _>(16)?.map(|c| c as i32),
        placement: from_json("job placement", &placement)?,
        submitted_at: dt(r.try_get(18)?)?,
        admitted_at: opt_dt(r.try_get(19)?)?,
        started_at: opt_dt(r.try_get(20)?)?,
        finished_at: opt_dt(r.try_get(21)?)?,
        deadline_at: opt_dt(r.try_get(22)?)?,
        cancel: r.try_get(23)?,
        discard: r.try_get(24)?,
        queue_position: r.try_get::<Option<i64>, _>(25)?.map(|p| p.max(0) as u32),
        waiting_on: from_json("job waiting_on", &waiting_on)?,
        estimated_start: opt_dt(r.try_get(27)?)?,
        owner_avatar: r.try_get(28)?,
    })
}

async fn insert(c: &mut SqliteConnection, j: &NewJob) -> Result<()> {
    sqlx::query(
        "INSERT INTO jobs (id, user_id, name, pipeline, spec, state, reason, message, priority, \
         resources, cu_rate, max_runtime, image, retries_left, submitted_at) \
         VALUES (?, ?, ?, ?, ?, 'queued', 'pending', '', ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&j.id)
    .bind(&j.user_id)
    .bind(&j.spec.name)
    .bind(&j.spec.pipeline)
    .bind(to_json(&j.spec))
    .bind(j.spec.priority.rank())
    .bind(to_json(&j.spec.total_resources()))
    .bind(j.cu_rate)
    .bind(j.max_runtime.secs() as i64)
    .bind(&j.image)
    .bind(i64::from(j.retries))
    .bind(ms(j.submitted_at))
    .execute(&mut *c)
    .await?;
    for after in &j.spec.after {
        sqlx::query("INSERT OR IGNORE INTO job_deps (job_id, after_id) VALUES (?, ?)")
            .bind(&j.id)
            .bind(after)
            .execute(&mut *c)
            .await?;
    }
    // In a pipeline a name is a stage, and this job is now that stage: the ones before it are
    // its history.
    if let Some(pipeline) = &j.spec.pipeline {
        sqlx::query(
            "UPDATE jobs SET superseded_at = ? WHERE user_id = ? AND pipeline = ? AND name = ? \
             AND id != ? AND superseded_at IS NULL",
        )
        .bind(ms(j.submitted_at))
        .bind(&j.user_id)
        .bind(pipeline)
        .bind(&j.spec.name)
        .bind(&j.id)
        .execute(&mut *c)
        .await?;
        // A dashboard the pipeline's manifest made for the stage follows it: its target was the
        // job that held the stage, so it is this one now. One somebody made by hand for a job
        // stays on that job.
        sqlx::query(
            "UPDATE dashboards SET spec = json_set(spec, '$.target.job', ?), updated_at = ? \
             WHERE user_id = ? AND pipeline = ? AND json_extract(spec, '$.target.job') IN \
             (SELECT id FROM jobs WHERE user_id = ? AND pipeline = ? AND name = ? AND id != ?)",
        )
        .bind(&j.id)
        .bind(ms(j.submitted_at))
        .bind(&j.user_id)
        .bind(pipeline)
        .bind(&j.user_id)
        .bind(pipeline)
        .bind(&j.spec.name)
        .bind(&j.id)
        .execute(&mut *c)
        .await?;
        // A control that looks after the stage looks after this job now, whoever made it: its
        // buttons are for what the stage is doing, not for a run that is over.
        let before: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM jobs WHERE user_id = ? AND pipeline = ? AND name = ? AND id != ?",
        )
        .bind(&j.user_id)
        .bind(pipeline)
        .bind(&j.spec.name)
        .bind(&j.id)
        .fetch_all(&mut *c)
        .await?;
        crate::controls::follow(&mut *c, &before, &j.id).await?;
    }
    Ok(())
}

/// Marks everything a pipeline holds as superseded: what a new apply of its name does before it
/// adds its own jobs, so a stage the new manifest no longer has does not linger as the
/// pipeline's.
async fn supersede_pipeline(
    c: &mut SqliteConnection,
    user_id: &str,
    pipeline: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "UPDATE jobs SET superseded_at = ? WHERE user_id = ? AND pipeline = ? \
         AND superseded_at IS NULL",
    )
    .bind(ms(now))
    .bind(user_id)
    .bind(pipeline)
    .execute(c)
    .await?;
    Ok(())
}

async fn by_id(c: &mut SqliteConnection, id: &str) -> Result<Option<JobRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {FROM} WHERE j.id = ?"
    )))
    .bind(id)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(job_from_row).transpose()
}

/// The newest job of `user_id` called `name`, for `after: [name]`.
async fn newest_named(
    c: &mut SqliteConnection,
    user_id: &str,
    name: &str,
) -> Result<Option<JobRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {FROM} WHERE j.user_id = ? AND j.name = ? \
         ORDER BY j.submitted_at DESC, j.id DESC LIMIT 1"
    )))
    .bind(user_id)
    .bind(name)
    .fetch_optional(c)
    .await?;
    row.as_ref().map(job_from_row).transpose()
}

/// Every unfinished job in queue order: priority, then submission time. One indexed query.
async fn unfinished(c: &mut SqliteConnection) -> Result<Vec<JobRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {FROM} WHERE j.state IN ('queued', 'starting', 'running') \
         ORDER BY j.priority DESC, j.submitted_at, j.id"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(job_from_row).collect()
}

/// Finished jobs still waiting to be discarded, or with pods or ledger left to settle.
async fn finished_pending(c: &mut SqliteConnection) -> Result<Vec<JobRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {FROM} WHERE j.state NOT IN ('queued', 'starting', 'running') \
         AND (j.discard = 1 OR j.cu_settled = 0 OR EXISTS (SELECT 1 FROM pods p WHERE p.workload_id = j.id))"
    )))
    .fetch_all(c)
    .await?;
    rows.iter().map(job_from_row).collect()
}

/// The states of the given jobs, for dependencies. Missing ids are left out.
async fn states(c: &mut SqliteConnection, ids: &[String]) -> Result<Vec<(String, JobState)>> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let row: Option<(String,)> = sqlx::query_as("SELECT state FROM jobs WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *c)
            .await?;
        if let Some((s,)) = row {
            out.push((id.clone(), state_of(&s)?));
        }
    }
    Ok(out)
}

/// Which jobs to list.
#[derive(Clone, Debug, Default)]
pub struct JobFilter {
    /// Only this user's; `None` for everyone's.
    pub user_id: Option<String>,
    /// Any of these states; empty for all.
    pub states: Vec<JobState>,
    pub name: Option<String>,
    pub pipeline: Option<String>,
    /// Older than this `(submitted_at, id)`, for paging newest first.
    pub before: Option<(DateTime<Utc>, String)>,
    pub limit: u32,
}

async fn list(c: &mut SqliteConnection, f: &JobFilter) -> Result<Vec<JobRow>> {
    let mut sql = format!("SELECT {JOB_COLUMNS} {FROM} WHERE 1 = 1");
    if f.user_id.is_some() {
        sql.push_str(" AND j.user_id = ?");
    }
    if !f.states.is_empty() {
        let marks = vec!["?"; f.states.len()].join(", ");
        sql.push_str(&format!(" AND j.state IN ({marks})"));
    }
    if f.name.is_some() {
        sql.push_str(" AND j.name = ?");
    }
    if f.pipeline.is_some() {
        sql.push_str(" AND j.pipeline = ?");
    }
    if f.before.is_some() {
        sql.push_str(" AND (j.submitted_at < ? OR (j.submitted_at = ? AND j.id < ?))");
    }
    sql.push_str(" ORDER BY j.submitted_at DESC, j.id DESC LIMIT ?");
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    if let Some(u) = &f.user_id {
        q = q.bind(u);
    }
    for s in &f.states {
        q = q.bind(s.as_str());
    }
    if let Some(n) = &f.name {
        q = q.bind(n);
    }
    if let Some(p) = &f.pipeline {
        q = q.bind(p);
    }
    if let Some((t, id)) = &f.before {
        q = q.bind(ms(*t)).bind(ms(*t)).bind(id);
    }
    q = q.bind(i64::from(f.limit.max(1)));
    let rows = q.fetch_all(c).await?;
    rows.iter().map(job_from_row).collect()
}

/// Jobs of one pipeline, oldest first.
async fn of_pipeline(
    c: &mut SqliteConnection,
    user_id: &str,
    pipeline: &str,
) -> Result<Vec<JobRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {FROM} WHERE j.user_id = ? AND j.pipeline = ? ORDER BY j.submitted_at, j.id"
    )))
    .bind(user_id)
    .bind(pipeline)
    .fetch_all(c)
    .await?;
    rows.iter().map(job_from_row).collect()
}

/// The jobs a pipeline is now: one per stage, without the ones a newer job or a newer apply
/// took the place of.
async fn current_of_pipeline(
    c: &mut SqliteConnection,
    user_id: &str,
    pipeline: &str,
) -> Result<Vec<JobRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {FROM} WHERE j.user_id = ? AND j.pipeline = ? \
         AND j.superseded_at IS NULL ORDER BY j.submitted_at, j.id"
    )))
    .bind(user_id)
    .bind(pipeline)
    .fetch_all(c)
    .await?;
    rows.iter().map(job_from_row).collect()
}

/// Every job of a user that is not finished.
async fn unfinished_of(c: &mut SqliteConnection, user_id: &str) -> Result<Vec<JobRow>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {JOB_COLUMNS} {FROM} WHERE j.user_id = ? AND j.state IN ('queued', 'starting', 'running')"
    )))
    .bind(user_id)
    .fetch_all(c)
    .await?;
    rows.iter().map(job_from_row).collect()
}

/// Jobs that list `id` in `after` and are still queued.
async fn dependents(c: &mut SqliteConnection, id: &str) -> Result<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT d.job_id FROM job_deps d JOIN jobs j ON j.id = d.job_id \
         WHERE d.after_id = ? AND j.state = 'queued'",
    )
    .bind(id)
    .fetch_all(c)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// Admission: `queued` to `starting`, with the placement, the next attempt, the rate fixed now,
/// and one pod row per worker, all at once. False if the job is no longer queued and startable.
async fn admit(
    c: &mut SqliteConnection,
    id: &str,
    placement: &[String],
    cu_rate: f64,
    pods: &[NewPod],
    now: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE jobs SET state = 'starting', reason = '', message = '', attempt = attempt + 1, \
         placement = ?, cu_rate = ?, admitted_at = ?, started_at = NULL, deadline_at = NULL, \
         exit_code = NULL, queue_position = NULL, waiting_on = '[]', estimated_start = NULL \
         WHERE id = ? AND state = 'queued' AND held = 0 AND cancel = 0",
    )
    .bind(to_json(&placement))
    .bind(cu_rate)
    .bind(ms(now))
    .bind(id)
    .execute(&mut *c)
    .await?
    .rows_affected()
        == 1;
    if done {
        insert_pod_rows(c, pods).await?;
    }
    Ok(done)
}

/// `starting` to `running`, setting when it started and its deadline.
async fn mark_running(
    c: &mut SqliteConnection,
    id: &str,
    attempt: u32,
    started_at: DateTime<Utc>,
    deadline_at: DateTime<Utc>,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE jobs SET state = 'running', started_at = ?, deadline_at = ? \
         WHERE id = ? AND state = 'starting' AND attempt = ?",
    )
    .bind(ms(started_at))
    .bind(ms(deadline_at))
    .bind(id)
    .bind(i64::from(attempt))
    .execute(&mut *c)
    .await?
    .rows_affected()
        == 1;
    if done {
        // The scheduler counts a running job's reservation to its deadline.
        sqlx::query("UPDATE pods SET deadline_at = ? WHERE workload_id = ? AND ended_at IS NULL")
            .bind(ms(deadline_at))
            .bind(id)
            .execute(c)
            .await?;
    }
    Ok(done)
}

/// How an attempt or a job ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Ending {
    pub state: JobState,
    pub reason: String,
    pub message: String,
    pub exit_code: Option<i32>,
}

/// To a finished state from any of `from`, ending the current attempt's pods. For an active job,
/// `attempt` must still be the current one.
async fn finish(
    c: &mut SqliteConnection,
    id: &str,
    from: &[JobState],
    attempt: Option<u32>,
    end: &Ending,
    now: DateTime<Utc>,
) -> Result<bool> {
    let marks = vec!["?"; from.len()].join(", ");
    let mut sql = format!(
        "UPDATE jobs SET state = ?, reason = ?, message = ?, exit_code = coalesce(?, exit_code), \
         finished_at = ?, cancel = 0, queue_position = NULL, waiting_on = '[]', \
         estimated_start = NULL WHERE id = ? AND state IN ({marks})"
    );
    if attempt.is_some() {
        sql.push_str(" AND attempt = ?");
    }
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(end.state.as_str())
        .bind(&end.reason)
        .bind(&end.message)
        .bind(end.exit_code.map(i64::from))
        .bind(ms(now))
        .bind(id);
    for s in from {
        q = q.bind(s.as_str());
    }
    if let Some(a) = attempt {
        q = q.bind(i64::from(a));
    }
    let done = q.execute(&mut *c).await?.rows_affected() == 1;
    if done {
        crate::pods::end_workload(c, id, now).await?;
    }
    Ok(done)
}

/// What a requeue spends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requeue {
    /// The job's own failure: spends one of its retries.
    Retry,
    /// Lost to the infrastructure: spends one of the platform's infrastructure retries.
    Infrastructure,
    /// Preempted for a more urgent job: spends nothing.
    Preempted,
}

/// Why an attempt goes back to the queue.
#[derive(Clone, Copy, Debug)]
pub struct Back<'a> {
    pub kind: Requeue,
    pub reason: &'a str,
    pub message: &'a str,
    /// The failed worker's exit code, when it had one.
    pub exit_code: Option<i32>,
}

/// An active attempt back to `queued`, keeping its place by its original submission time.
async fn requeue(
    c: &mut SqliteConnection,
    id: &str,
    attempt: u32,
    back: &Back<'_>,
    now: DateTime<Utc>,
) -> Result<bool> {
    let Back {
        kind,
        reason,
        message,
        exit_code,
    } = *back;
    let spend = match kind {
        Requeue::Retry => ", retries_left = retries_left - 1",
        Requeue::Infrastructure => ", infra_retries = infra_retries + 1",
        Requeue::Preempted => "",
    };
    let sql = format!(
        "UPDATE jobs SET state = 'queued', reason = ?, message = ?, exit_code = ?, placement = '[]', \
         admitted_at = NULL, started_at = NULL, deadline_at = NULL{spend} \
         WHERE id = ? AND state IN ('starting', 'running') AND attempt = ? AND cancel = 0"
    );
    let done = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(reason)
        .bind(message)
        .bind(exit_code.map(i64::from))
        .bind(id)
        .bind(i64::from(attempt))
        .execute(&mut *c)
        .await?
        .rows_affected()
        == 1;
    if done {
        crate::pods::end_workload(c, id, now).await?;
    }
    Ok(done)
}

/// Why a queued job waits, as the scheduler worked it out.
#[derive(Clone, Debug, PartialEq)]
pub struct Wait {
    pub id: String,
    pub reason: String,
    pub message: String,
    pub position: u32,
    pub waiting_on: Vec<String>,
    pub estimated_start: Option<DateTime<Utc>>,
}

async fn record_waits(c: &mut SqliteConnection, waits: &[Wait]) -> Result<()> {
    for w in waits {
        sqlx::query(
            "UPDATE jobs SET reason = ?, message = ?, queue_position = ?, waiting_on = ?, \
             estimated_start = ? WHERE id = ? AND state = 'queued'",
        )
        .bind(&w.reason)
        .bind(&w.message)
        .bind(i64::from(w.position))
        .bind(to_json(&w.waiting_on))
        .bind(w.estimated_start.map(ms))
        .bind(&w.id)
        .execute(&mut *c)
        .await?;
    }
    Ok(())
}

/// What happened when cancelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancel {
    /// It was queued and is now cancelled.
    Cancelled,
    /// It is starting or running; the job controller stops its pods and then cancels it.
    Requested,
    /// It had already finished.
    Finished,
    NotFound,
}

async fn cancel(
    c: &mut SqliteConnection,
    id: &str,
    message: &str,
    now: DateTime<Utc>,
) -> Result<Cancel> {
    let queued = sqlx::query(
        "UPDATE jobs SET state = 'cancelled', reason = ?, message = ?, finished_at = ?, \
         queue_position = NULL, waiting_on = '[]', estimated_start = NULL \
         WHERE id = ? AND state = 'queued'",
    )
    .bind(reason::CANCELLED)
    .bind(message)
    .bind(ms(now))
    .bind(id)
    .execute(&mut *c)
    .await?
    .rows_affected();
    if queued == 1 {
        return Ok(Cancel::Cancelled);
    }
    let active = sqlx::query(
        "UPDATE jobs SET cancel = 1, message = ? WHERE id = ? AND state IN ('starting', 'running')",
    )
    .bind(message)
    .bind(id)
    .execute(&mut *c)
    .await?
    .rows_affected();
    if active == 1 {
        return Ok(Cancel::Requested);
    }
    let exists: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM jobs WHERE id = ?")
        .bind(id)
        .fetch_optional(c)
        .await?;
    Ok(if exists.is_some() {
        Cancel::Finished
    } else {
        Cancel::NotFound
    })
}

/// A change to a queued job.
#[derive(Clone, Debug, Default)]
pub struct JobChanges {
    pub priority: Option<Priority>,
    /// Resolved ids.
    pub after: Option<Vec<String>>,
    pub held: Option<bool>,
}

/// Changes a queued job. False when it is no longer queued.
async fn patch(c: &mut SqliteConnection, id: &str, ch: &JobChanges) -> Result<bool> {
    let Some(mut job) = by_id(&mut *c, id).await? else {
        return Ok(false);
    };
    if job.state != JobState::Queued {
        return Ok(false);
    }
    if let Some(p) = ch.priority {
        job.spec.priority = p;
    }
    if let Some(after) = &ch.after {
        job.spec.after = after.clone();
    }
    let held = ch.held.unwrap_or(job.held);
    let done = sqlx::query(
        "UPDATE jobs SET spec = ?, priority = ?, held = ? WHERE id = ? AND state = 'queued'",
    )
    .bind(to_json(&job.spec))
    .bind(job.spec.priority.rank())
    .bind(held)
    .bind(id)
    .execute(&mut *c)
    .await?
    .rows_affected()
        == 1;
    if done && let Some(after) = &ch.after {
        sqlx::query("DELETE FROM job_deps WHERE job_id = ?")
            .bind(id)
            .execute(&mut *c)
            .await?;
        for a in after {
            sqlx::query("INSERT OR IGNORE INTO job_deps (job_id, after_id) VALUES (?, ?)")
                .bind(id)
                .bind(a)
                .execute(&mut *c)
                .await?;
        }
    }
    Ok(done)
}

/// Marks a job to be deleted once it has finished.
async fn mark_discard(c: &mut SqliteConnection, id: &str) -> Result<()> {
    sqlx::query("UPDATE jobs SET discard = 1 WHERE id = ?")
        .bind(id)
        .execute(c)
        .await?;
    Ok(())
}

/// Deletes a finished job, its events and its dependencies. False if it is not finished.
async fn delete(c: &mut SqliteConnection, id: &str) -> Result<bool> {
    let done = sqlx::query(
        "DELETE FROM jobs WHERE id = ? AND state NOT IN ('queued', 'starting', 'running')",
    )
    .bind(id)
    .execute(&mut *c)
    .await?
    .rows_affected()
        == 1;
    if done {
        sqlx::query("DELETE FROM workload_events WHERE workload_id = ?")
            .bind(id)
            .execute(&mut *c)
            .await?;
        sqlx::query("DELETE FROM job_deps WHERE after_id = ?")
            .bind(id)
            .execute(c)
            .await?;
    }
    Ok(done)
}

/// Settles a finished job's compute units.
async fn settle(c: &mut SqliteConnection, id: &str, cu_used: f64) -> Result<()> {
    sqlx::query("UPDATE jobs SET cu_used = ?, cu_settled = 1 WHERE id = ? AND state NOT IN ('queued', 'starting', 'running')")
        .bind(cu_used)
        .bind(id)
        .execute(c)
        .await?;
    Ok(())
}

/// Counts of a user's jobs by phase, for the usage views.
async fn counts(c: &mut SqliteConnection) -> Result<Vec<(String, u32, u32)>> {
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT user_id, sum(state IN ('starting', 'running')), sum(state = 'queued') \
         FROM jobs WHERE state IN ('queued', 'starting', 'running') GROUP BY user_id",
    )
    .fetch_all(c)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(u, r, q)| (u, r.max(0) as u32, q.max(0) as u32))
        .collect())
}

/// Every pipeline name a user's jobs, services, dashboards and controls carry, with when it was
/// first used. A pipeline made only of dashboards or controls is a pipeline too.
async fn pipeline_names(
    c: &mut SqliteConnection,
    user_id: Option<&str>,
) -> Result<Vec<(String, String, DateTime<Utc>)>> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT user_id, pipeline, min(at) FROM ( \
           SELECT user_id, pipeline, submitted_at AS at FROM jobs WHERE pipeline IS NOT NULL \
           UNION ALL \
           SELECT user_id, pipeline, created_at AS at FROM services WHERE pipeline IS NOT NULL AND deleted_at IS NULL \
           UNION ALL \
           SELECT user_id, pipeline, created_at AS at FROM dashboards WHERE pipeline IS NOT NULL AND user_id IS NOT NULL \
           UNION ALL \
           SELECT user_id, pipeline, created_at AS at FROM controls WHERE pipeline IS NOT NULL \
         ) WHERE ?1 IS NULL OR user_id = ?1 GROUP BY user_id, pipeline ORDER BY min(at) DESC",
    )
    .bind(user_id)
    .fetch_all(c)
    .await?;
    rows.into_iter()
        .map(|(u, p, at)| Ok((u, p, dt(at)?)))
        .collect()
}

reads! {
    fn job_by_id(id: &str) -> Option<JobRow> = by_id;
    fn newest_job_named(user_id: &str, name: &str) -> Option<JobRow> = newest_named;
    fn unfinished_jobs() -> Vec<JobRow> = unfinished;
    fn finished_jobs_pending() -> Vec<JobRow> = finished_pending;
    fn job_states(ids: &[String]) -> Vec<(String, JobState)> = states;
    fn list_jobs(filter: &JobFilter) -> Vec<JobRow> = list;
    fn pipeline_jobs(user_id: &str, pipeline: &str) -> Vec<JobRow> = of_pipeline;
    fn current_pipeline_jobs(user_id: &str, pipeline: &str) -> Vec<JobRow> = current_of_pipeline;
    fn unfinished_jobs_of(user_id: &str) -> Vec<JobRow> = unfinished_of;
    fn queued_dependents(id: &str) -> Vec<String> = dependents;
    fn job_counts() -> Vec<(String, u32, u32)> = counts;
    fn pipelines(user_id: Option<&str>) -> Vec<(String, String, DateTime<Utc>)> = pipeline_names;
}

writes! {
    fn insert_job(job: &NewJob) -> () = insert;
    fn supersede_pipeline_jobs(user_id: &str, pipeline: &str, now: DateTime<Utc>) -> () = supersede_pipeline;
    fn admit_job(id: &str, placement: &[String], cu_rate: f64, pods: &[NewPod], now: DateTime<Utc>) -> bool = admit;
    fn mark_job_running(id: &str, attempt: u32, started_at: DateTime<Utc>, deadline_at: DateTime<Utc>) -> bool = mark_running;
    fn finish_job(id: &str, from: &[JobState], attempt: Option<u32>, end: &Ending, now: DateTime<Utc>) -> bool = finish;
    fn requeue_job(id: &str, attempt: u32, back: &Back<'_>, now: DateTime<Utc>) -> bool = requeue;
    fn record_waits(waits: &[Wait]) -> () = record_waits;
    fn cancel_job(id: &str, message: &str, now: DateTime<Utc>) -> Cancel = cancel;
    fn patch_job(id: &str, changes: &JobChanges) -> bool = patch;
    fn discard_job_when_done(id: &str) -> () = mark_discard;
    fn delete_job(id: &str) -> bool = delete;
    fn settle_job(id: &str, cu_used: f64) -> () = settle;
}
