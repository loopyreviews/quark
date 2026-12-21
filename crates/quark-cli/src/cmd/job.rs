//! `quark job`, `quark jobs`, `quark queue` and `quark estimate`.

use std::time::Duration;

use quark_model::{Estimate, Job, JobState, exit, job::reason};
use serde_json::{Map, Value, json};

use super::{
    Piped, copy_stream, done, job_path, list_limit, pipe_stream, poll, resolve_job, resolve_jobs,
    show,
};
use crate::Ctx;
use crate::cli::{
    EstimateArgs, JobListArgs, JobSub, JobSubmitArgs, JobWaitTarget, QueueArgs, check_job_states,
};
use crate::client::{Call, Client, idempotency_key};
use crate::error::{CliError, Result};
use crate::input::confirm;
use crate::output::{Format, parse};
use crate::{render, spec};

pub fn run(ctx: &Ctx, cmd: JobSub) -> Result<i32> {
    match cmd {
        JobSub::Estimate(a) => estimate(ctx, a),
        JobSub::Submit(a) => submit(ctx, a),
        JobSub::List(a) => list(ctx, a),
        JobSub::Get(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            show(ctx, &c.get(&job_path(&id))?, render::job)
        }
        JobSub::Logs(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            let call = Call::get(format!("{}/logs", job_path(&id)))
                .flag("follow", a.follow)
                .query_opt("tail", a.tail)
                .query_opt("since", a.since.map(|d| d.secs()))
                .query_opt("worker", a.worker)
                .query_opt("attempt", a.attempt)
                .flag("timestamps", a.timestamps);
            if a.follow {
                follow_logs(ctx, &c, &id, call, None)
            } else {
                stream_once(&c, call)
            }
        }
        JobSub::Events(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            show(
                ctx,
                &c.get(&format!("{}/events", job_path(&id)))?,
                render::events,
            )
        }
        JobSub::Cancel(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!("Cancel job {id}? Its pods stop and what it used is charged."),
            )?;
            let v = c.send(
                Call::post(format!("{}/cancel", job_path(&id)))
                    .action(format!("cancel the job {id}")),
            )?;
            show(ctx, &v, render::job)
        }
        JobSub::Retry(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            if a.dry_run {
                // A retry submits the same spec again, so its estimate is the spec's estimate.
                let job: Job = parse(&c.get(&job_path(&id))?)?;
                let body = serde_json::to_value(&job.spec)
                    .map_err(|e| CliError::local(format!("Could not encode the spec: {e}.")))?;
                let v = c.send(Call::post("/jobs").query("dry_run", "true").json(body))?;
                return report_estimate(ctx, &v);
            }
            let key = idempotency_key(a.write.idempotency_key.as_deref())?;
            let v = c.send(
                Call::post(format!("{}/retry", job_path(&id)))
                    .key(Some(key))
                    .action(format!("submit job {id} again")),
            )?;
            if a.wait {
                let job: Job = parse(&v)?;
                ctx.out
                    .note(&format!("Submitted {} as a retry of {id}.", job.id));
                return wait_and_report(
                    ctx,
                    &c,
                    &job.id,
                    JobWaitTarget::Finished,
                    a.timeout.map(|d| Duration::from_secs(d.secs())),
                    Duration::from_secs(2),
                );
            }
            show(ctx, &v, render::job)
        }
        JobSub::Hold(a) => patch(ctx, &a.job, json!({"held": true})),
        JobSub::Release(a) => patch(ctx, &a.job, json!({"held": false})),
        JobSub::Priority(a) => patch(ctx, &a.job, json!({"priority": a.priority.as_str()})),
        JobSub::After(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            let after = if a.clear {
                Vec::new()
            } else {
                resolve_jobs(&c, &a.after)?
            };
            let v = c.send(
                Call::new(reqwest::Method::PATCH, job_path(&id)).json(json!({ "after": after })),
            )?;
            show(ctx, &v, render::job)
        }
        JobSub::Delete(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!("Delete job {id} and its logs?"),
            )?;
            c.send(
                Call::new(reqwest::Method::DELETE, job_path(&id))
                    .action(format!("delete the job {id}")),
            )?;
            done(ctx, &format!("Deleted job {id}."), &id)
        }
        JobSub::Wait(a) => {
            let c = ctx.authed()?;
            let id = resolve_job(&c, &a.job)?;
            let timeout = a.wait.timeout.map(|d| Duration::from_secs(d.secs()));
            wait_and_report(
                ctx,
                &c,
                &id,
                a.until.unwrap_or(JobWaitTarget::Finished),
                timeout,
                Duration::from_secs(a.wait.interval.secs()),
            )
        }
    }
}

fn patch(ctx: &Ctx, job: &str, body: Value) -> Result<i32> {
    let c = ctx.authed()?;
    let id = resolve_job(&c, job)?;
    let v = c.send(Call::new(reqwest::Method::PATCH, job_path(&id)).json(body))?;
    show(ctx, &v, render::job)
}

pub fn list(ctx: &Ctx, a: JobListArgs) -> Result<i32> {
    check_job_states(&a.state).map_err(|e| CliError::usage(format!("--state: {e}.")))?;
    let c = ctx.authed()?;
    let mut call = Call::get("/jobs")
        .query_opt("name", a.name.as_deref())
        .query_opt("pipeline", a.pipeline.as_deref())
        .query_opt("user", a.user.as_deref())
        .flag("all", a.all);
    for s in &a.state {
        call = call.query("state", s);
    }
    let v = c.list(call, list_limit(ctx, &a.list), a.list.cursor.clone())?;
    show(ctx, &v, render::jobs)
}

pub fn queue(ctx: &Ctx, a: QueueArgs) -> Result<i32> {
    let c = ctx.authed()?;
    let v = c.send(Call::get("/queue").query_opt("pool", a.pool.as_deref()))?;
    show(ctx, &v, render::queue)
}

/// The exit status a dry run or estimate predicts: 0 if it would be accepted, 2 if no node can
/// ever run it, 3 if the policy refuses it.
fn estimate_verdict(e: &Estimate) -> Option<CliError> {
    if !e.schedulable {
        let gpu = e.violations.iter().any(|v| v.field == "resources.gpu");
        return Some(
            CliError::api(
                quark_model::ErrorCode::Unschedulable,
                "No node could ever run this as specified.",
            )
            .with_violations(e.violations.clone())
            .hint(if gpu {
                "quark node list shows the GPUs and the runtimes each node has."
            } else {
                "Ask for less per worker: quark capacity shows the largest worker that fits."
            }),
        );
    }
    if !e.violations.is_empty() {
        return Some(
            CliError::from(quark_model::ApiError::policy(e.violations.clone()))
                .hint("Change the fields named, or ask an admin."),
        );
    }
    None
}

/// Prints an estimate; when it predicts a refusal, also prints that on stderr and returns its exit.
fn report_estimate(ctx: &Ctx, v: &Value) -> Result<i32> {
    show(ctx, v, render::estimate)?;
    let e: Estimate = parse(v)?;
    match estimate_verdict(&e) {
        Some(err) => Err(err),
        None => Ok(exit::OK),
    }
}

fn submit(ctx: &Ctx, a: JobSubmitArgs) -> Result<i32> {
    let mut job_spec = spec::job_spec(&a.spec)?;
    let c = ctx.authed()?;
    job_spec.after = resolve_jobs(&c, &job_spec.after)?;
    let body = serde_json::to_value(&job_spec)
        .map_err(|e| CliError::local(format!("Could not encode the spec: {e}.")))?;
    if a.dry_run {
        let v = c.send(Call::post("/jobs").query("dry_run", "true").json(body))?;
        return report_estimate(ctx, &v);
    }
    let key = idempotency_key(a.write.idempotency_key.as_deref())?;
    let v = c.send(
        Call::post("/jobs")
            .json(body)
            .key(Some(key))
            .action(format!("create the job {}", job_spec.name)),
    )?;
    let job: Job = parse(&v)?;
    let timeout = a.timeout.map(|d| Duration::from_secs(d.secs()));
    if a.follow {
        ctx.out
            .status(&format!("Submitted job {} ({}).", job.id, job.spec.name));
        let call = Call::get(format!("{}/logs", job_path(&job.id))).flag("follow", true);
        return follow_logs(ctx, &c, &job.id, call, timeout);
    }
    if a.wait {
        ctx.out
            .status(&format!("Submitted job {} ({}).", job.id, job.spec.name));
        return wait_and_report(
            ctx,
            &c,
            &job.id,
            JobWaitTarget::Finished,
            timeout,
            Duration::from_secs(2),
        );
    }
    show(ctx, &v, render::job)
}

/// `quark estimate`, alone or comparing shapes.
pub fn estimate(ctx: &Ctx, a: EstimateArgs) -> Result<i32> {
    let base = spec::job_value(&a.spec)?;
    let c = ctx.authed()?;
    if a.compare.is_empty() {
        let mut s = spec::job_from_value(base)?;
        s.after = resolve_jobs(&c, &s.after)?;
        let v = c.send(Call::post("/estimate").json(to_value(&s)?))?;
        return report_estimate(ctx, &v);
    }
    // Build every shape first, so a typo in the last one fails before any request. The shape as
    // given comes first, with no changes, so every other row has something to compare with.
    let mut first = spec::job_from_value(base.clone())?;
    first.after = resolve_jobs(&c, &first.after)?;
    let mut shapes = vec![(Map::new(), first)];
    for shape in &a.compare {
        let mut m = base.clone();
        let applied = spec::apply_shape(&mut m, shape)?;
        let mut s = spec::job_from_value(m)?;
        s.after = resolve_jobs(&c, &s.after)?;
        shapes.push((applied, s));
    }
    // Estimates are independent reads: ask for them in parallel.
    let results: Vec<Result<Value>> = std::thread::scope(|scope| {
        let handles: Vec<_> = shapes
            .iter()
            .map(|(_, s)| {
                let c = c.clone();
                let body = to_value(s);
                scope.spawn(move || c.send(Call::post("/estimate").json(body?)))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(CliError::local("An estimate thread failed.")))
            })
            .collect()
    });
    let mut rows = Vec::new();
    let mut first_error = None;
    for ((applied, _), r) in shapes.into_iter().zip(results) {
        let mut row = Map::new();
        row.insert("shape".into(), Value::Object(applied));
        match r {
            Ok(v) => {
                row.insert("estimate".into(), v);
            }
            Err(e) => {
                row.insert(
                    "error".into(),
                    serde_json::to_value(&e).unwrap_or(Value::Null),
                );
                first_error.get_or_insert(e);
            }
        }
        rows.push(Value::Object(row));
    }
    let v = Value::Array(rows);
    show(ctx, &v, render::comparison)?;
    // Every shape failing is a failure of the command; some failing is visible in the rows.
    if v.as_array()
        .is_some_and(|rows| rows.iter().all(|r| r.get("error").is_some()))
        && let Some(e) = first_error
    {
        return Err(e);
    }
    Ok(exit::OK)
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value> {
    serde_json::to_value(v).map_err(|e| CliError::local(format!("Could not encode the spec: {e}.")))
}

/// Prints logs once (no follow).
fn stream_once(c: &Client, call: Call) -> Result<i32> {
    let resp = c.stream(call)?;
    if pipe_stream(resp)? == Piped::Broke {
        return Err(
            CliError::unavailable("The log stream broke off before it ended.")
                .hint("Run the command again; --tail limits how much is sent."),
        );
    }
    Ok(exit::OK)
}

/// Streams logs until the job ends, reconnecting if the stream breaks while it still runs, then
/// exits with the job's outcome.
///
/// The server sends a followed job each attempt in turn, from the first line of each, and
/// picks a log up where the cluster cut it. What is left to do here is to come back when the
/// connection to the server itself is lost.
fn follow_logs(
    ctx: &Ctx,
    c: &Client,
    id: &str,
    call: Call,
    timeout: Option<Duration>,
) -> Result<i32> {
    let start = std::time::Instant::now();
    // The attempt the reader named, if any: its log alone is read, and following ends with it.
    let named: Option<u32> = call
        .query
        .iter()
        .find(|(k, _)| k == "attempt")
        .and_then(|(_, v)| v.parse().ok());
    let first = call.clone();
    let mut call = call;
    let mut written = 0u64;
    loop {
        let resp = c.stream(call.clone());
        let ended_cleanly = match resp {
            Ok(r) => {
                let (how, n) = copy_stream(r)?;
                written += n;
                match how {
                    Piped::Ended => true,
                    Piped::Broke => false,
                    // The reader left, as `head` does after its lines. The job is not ours to
                    // judge any more: stop without waiting for it.
                    Piped::Unread => return Ok(exit::OK),
                }
            }
            Err(e) if e.exit == exit::UNAVAILABLE => false,
            Err(e) => return Err(e),
        };
        let job: Job = parse(&c.get(&job_path(id))?)?;
        if job.state.is_terminal() {
            // A job can be over before a line of it was followed. Its log is kept: read it
            // once, so following a job that has ended shows what it wrote.
            if written == 0 {
                let mut once = first.clone();
                once.query.retain(|(k, _)| k != "follow");
                if let Ok(r) = c.stream(once)
                    && copy_stream(r)?.0 == Piped::Unread
                {
                    return Ok(exit::OK);
                }
            }
            return finish_job(ctx, &job, false);
        }
        // The named attempt is over and the job has gone on to another: nothing more of it
        // will be written.
        if ended_cleanly && named.is_some_and(|n| job.attempt > n) {
            return Ok(exit::OK);
        }
        if let Some(t) = timeout
            && start.elapsed() >= t
        {
            return Err(CliError::timeout(format!(
                "Job {id} is still {} after {}.",
                job.state.as_str(),
                crate::output::short_duration(t.as_secs())
            ))
            .hint(format!(
                "Nothing was cancelled. Follow it again with quark job logs {id} --follow."
            )));
        }
        if !ended_cleanly {
            ctx.out.warn(
                "The log stream broke off; reconnecting. Lines written in between may be missing.",
            );
        }
        // The stream closed early: wait a moment and come back. Lines already printed are not
        // asked for again; with none printed, the first question still stands.
        std::thread::sleep(Duration::from_secs(2));
        if written > 0 {
            call.query.retain(|(k, _)| k != "tail" && k != "since");
            call = call.query("tail", 0);
        }
    }
}

/// Where a job is relative to a wait target: reached, still on its way, or never going to.
enum Progress {
    Reached,
    Waiting,
    Missed,
}

fn progress(job: &Job, target: JobWaitTarget) -> Progress {
    let reached = match target {
        JobWaitTarget::Finished => job.state.is_terminal(),
        JobWaitTarget::Starting => job.admitted_at.is_some() || job.state.is_active(),
        JobWaitTarget::Running => job.state == JobState::Running || job.started_at.is_some(),
    };
    if reached {
        Progress::Reached
    } else if job.state.is_terminal() {
        Progress::Missed
    } else {
        Progress::Waiting
    }
}

fn status_line(job: &Job) -> String {
    let mut s = format!("{} ({}): {}", job.id, job.spec.name, job.state.as_str());
    if let Some(r) = &job.reason
        && r != job.state.as_str()
    {
        s.push_str(&format!(" ({r}"));
        if let Some(q) = &job.queue {
            s.push_str(&format!(", position {}", q.position));
        }
        s.push(')');
    }
    if job.held {
        s.push_str(", held");
    }
    s
}

/// Waits for a job and reports it: the job on stdout, the outcome in the exit status.
pub fn wait_and_report(
    ctx: &Ctx,
    c: &Client,
    id: &str,
    target: JobWaitTarget,
    timeout: Option<Duration>,
    interval: Duration,
) -> Result<i32> {
    let mut last: Option<Value> = None;
    let result = poll(ctx, timeout, interval, &format!("Job {id}"), || {
        let v = c.get(&job_path(id))?;
        let job: Job = parse(&v)?;
        last = Some(v.clone());
        Ok(match progress(&job, target) {
            Progress::Reached | Progress::Missed => Ok((v, job)),
            Progress::Waiting => Err(status_line(&job)),
        })
    });
    match result {
        Ok((v, job)) => {
            show(ctx, &v, render::job)?;
            match progress(&job, target) {
                Progress::Reached if target != JobWaitTarget::Finished => Ok(exit::OK),
                _ => finish_job(ctx, &job, true),
            }
        }
        Err(e) => {
            // On a timeout the caller still gets the job as it was last seen.
            if e.exit == exit::TIMEOUT
                && let Some(v) = &last
            {
                show(ctx, v, render::job)?;
            }
            Err(e)
        }
    }
}

/// Exit 0 for a job that succeeded; otherwise an error that says why and what to do next.
fn finish_job(ctx: &Ctx, job: &Job, printed: bool) -> Result<i32> {
    if job.state == JobState::Succeeded {
        if !printed && ctx.out.format == Format::Table {
            ctx.out.note(&format!("Job {} succeeded.", job.id));
        }
        return Ok(exit::OK);
    }
    let why = job
        .message
        .clone()
        .or_else(|| job.reason.clone())
        .unwrap_or_else(|| job.state.as_str().to_string());
    let mut msg = format!(
        "Job {} ({}) ended {}: {why}",
        job.id,
        job.spec.name,
        job.state.as_str().replace('_', " ")
    );
    if let Some(code) = job.exit_code {
        msg.push_str(&format!(" (exit code {code})"));
    }
    if !msg.ends_with('.') {
        msg.push('.');
    }
    let hint = match job.reason.as_deref() {
        Some(reason::OUT_OF_MEMORY) => "It used more memory than it asked for: submit it again with a larger --memory.".to_string(),
        Some(reason::IMAGE_PULL) => "The image could not be pulled: check its name, and quark image tags <repository> for what was pushed.".to_string(),
        Some(reason::DEADLINE) => "It ran past its max_runtime: submit it again with a larger --max-runtime.".to_string(),
        Some(reason::DEPENDENCY_FAILED) => "A job in its after list did not succeed: look at that job first. In a pipeline, retrying that job runs this one again after it.".to_string(),
        Some(reason::CANCELLED) => "It was cancelled.".to_string(),
        Some(reason::UNSCHEDULABLE) => "No node can run it as specified: quark capacity shows the largest worker that fits.".to_string(),
        _ => format!("Read its logs: quark job logs {}.", job.id),
    };
    Err(CliError::workload_failed(msg).hint(hint))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(state: JobState) -> Job {
        let v = json!({
            "id": "j-0000000000", "owner": "ada",
            "spec": {"name": "t", "image": "ada/t:1", "resources": {"cpu": 1, "memory": "1Gi"}},
            "state": state.as_str(), "cu": {"rate": 1.0, "reserved": 0.0, "used": 0.0},
            "max_runtime": 3600, "attempt": 1, "submitted_at": "2026-01-01T00:00:00Z"
        });
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn wait_targets() {
        assert!(matches!(
            progress(&job(JobState::Queued), JobWaitTarget::Finished),
            Progress::Waiting
        ));
        assert!(matches!(
            progress(&job(JobState::Running), JobWaitTarget::Running),
            Progress::Reached
        ));
        assert!(matches!(
            progress(&job(JobState::Failed), JobWaitTarget::Running),
            Progress::Missed
        ));
        let mut j = job(JobState::Succeeded);
        j.started_at = j.submitted_at.into();
        assert!(matches!(
            progress(&j, JobWaitTarget::Running),
            Progress::Reached
        ));
        assert!(matches!(
            progress(&job(JobState::Starting), JobWaitTarget::Starting),
            Progress::Reached
        ));
    }
}
