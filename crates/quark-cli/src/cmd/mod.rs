//! Running commands. Each module covers one noun; this one dispatches and holds what they share.

use std::io::Write;
use std::time::{Duration, Instant};

use quark_model::ids::{IdKind, is_id};
use quark_model::{Job, Violation};
use serde_json::Value;

use crate::Ctx;
use crate::cli::{Command, ListArgs};
use crate::client::{Call, Client, seg};
use crate::error::{CliError, Result};
use crate::output::{Format, parse, print_stdout};

mod admin;
mod auth;
mod image;
mod job;
mod observe;
mod pipeline;
mod service;
mod store;
mod tools;
mod update;

pub fn run(ctx: &Ctx, command: Command) -> Result<i32> {
    match command {
        Command::Auth(a) => auth::run(ctx, a.command),
        Command::Whoami(_) => auth::whoami(ctx),
        Command::Token(a) => auth::token(ctx, a.command),
        Command::Profile(a) => auth::profile(ctx, a.command),
        Command::Job(a) => job::run(ctx, a.command),
        Command::Jobs(a) => job::list(ctx, a),
        Command::Queue(a) => job::queue(ctx, a),
        Command::Estimate(a) => job::estimate(ctx, a),
        Command::Service(a) => service::run(ctx, a.command),
        Command::Apply(a) => pipeline::apply(ctx, a),
        Command::Pipeline(a) => pipeline::run(ctx, a.command),
        Command::Image(a) => image::run(ctx, a.command),
        Command::Registry(a) => image::registry(ctx, a.command),
        Command::Secret(a) => store::secret(ctx, a.command),
        Command::Volume(a) => store::volume(ctx, a.command),
        Command::Dashboard(a) => observe::dashboard(ctx, a.command),
        Command::Metrics(a) => observe::metrics(ctx, a.command),
        Command::Control(a) => observe::control(ctx, a.command),
        Command::Integration(a) => admin::integration(ctx, a.command),
        Command::Node(a) => admin::node(ctx, a.command),
        Command::Capacity(_) => admin::capacity(ctx),
        Command::Usage(a) => admin::usage(ctx, a),
        Command::User(a) => admin::user(ctx, a.command),
        Command::Settings(a) => admin::settings(ctx, a.command),
        Command::Audit(a) => admin::audit(ctx, a),
        Command::Events(a) => tools::events(ctx, a),
        Command::Api(a) => tools::api(ctx, a),
        Command::Doctor(_) => tools::doctor(ctx),
        Command::Version(a) => tools::version(ctx, a),
        Command::Update(a) => update::run(ctx, a),
        Command::Completion(a) => tools::completion(a),
        Command::Explain(a) => tools::explain(ctx, a),
        Command::Skills(a) => tools::skills(ctx, a.command),
    }
}

/// Prints an API value with a table renderer and returns exit 0.
pub(crate) fn show(ctx: &Ctx, v: &Value, table: fn(bool, &Value) -> Result<String>) -> Result<i32> {
    let color = ctx.out.color;
    ctx.out.emit(v, |v| table(color, v))?;
    Ok(0)
}

/// URL commands print lines even through a pipe, unless a document format was requested.
fn url_format(ctx: &Ctx) -> Format {
    if ctx.global.json {
        Format::Json
    } else {
        ctx.global.output.unwrap_or(Format::Table)
    }
}

/// Add CLI guidance to a creation result, keeping all the server's fields in place.
fn show_created(
    ctx: &Ctx,
    mut v: Value,
    kind: &str,
    table: fn(bool, &Value) -> Result<String>,
) -> Result<i32> {
    let mut warnings = Vec::new();
    let mut check = |kind: &str, item: &Value| {
        if item["urls"].as_array().is_some_and(Vec::is_empty) {
            let name = item["spec"]["name"].as_str().unwrap_or_default();
            warnings.push(format!("{kind} {name} has no gateway address. Ask an admin for a private gateway URL or a free port. Only if sharing was requested, set expose.public: true (--public) with password access. This needs public_services and a ready domain."));
        }
    };
    if kind == "pipeline" {
        for (key, noun) in [("services", "Service"), ("controls", "Control")] {
            for item in v[key].as_array().into_iter().flatten() {
                check(noun, item);
            }
        }
    } else {
        check(kind, &v);
    }
    if !warnings.is_empty() {
        if matches!(ctx.out.format, Format::Table | Format::Name) {
            for warning in &warnings {
                ctx.out.warn(warning);
            }
        }
        v["warnings"] = serde_json::json!(warnings);
    }
    show(ctx, &v, table)
}

/// Reports a change that answered with no body (a delete). People get a sentence, `-o name`
/// gets the id, and JSON and YAML get nothing: the API returned nothing and exit 0 says it worked.
pub(crate) fn done(ctx: &Ctx, sentence: &str, id: &str) -> Result<i32> {
    match ctx.out.format {
        Format::Table => print_stdout(&format!("{sentence}\n"))?,
        Format::Name => print_stdout(&format!("{id}\n"))?,
        Format::Json | Format::Yaml => {}
    }
    Ok(0)
}

/// How many items a list fetches: `--limit 0` is all, `--limit N` is N, and with no flag a
/// terminal gets one screenful while anything else gets everything.
pub(crate) fn list_limit(ctx: &Ctx, l: &ListArgs) -> Option<usize> {
    match l.limit {
        Some(0) => None,
        Some(n) => Some(n),
        None if ctx.out.stdout_tty && ctx.out.format == Format::Table => {
            Some(quark_model::PAGE_DEFAULT as usize)
        }
        None => None,
    }
}

/// The pipeline view alone knows which jobs still hold stages. The jobs list includes history.
pub(crate) fn resolve_job(client: &Client, reference: &str) -> Result<String> {
    let r = reference.trim();
    if is_id(IdKind::Job, r) {
        return Ok(r.to_string());
    }
    if r.is_empty() {
        return Err(CliError::usage("A job id or name is required."));
    }
    if let Some((pipeline, stage)) = r.split_once('/') {
        if pipeline.is_empty() || stage.is_empty() || stage.contains('/') {
            return Err(CliError::usage("Name a stage as PIPELINE/STAGE."));
        }
        return current_stage(client, pipeline, stage);
    }
    let page = client.list(Call::get("/jobs").query("name", r), None, None)?;
    let jobs: Vec<Job> = parse(&page["items"])?;
    resolve_name(r, &jobs, |pipeline| current_stage(client, pipeline, r))
}

fn resolve_name(
    r: &str,
    jobs: &[Job],
    current: impl FnOnce(&str) -> Result<String>,
) -> Result<String> {
    let matching: Vec<&Job> = jobs.iter().filter(|j| j.spec.name == r).collect();
    let pipelines = matching
        .iter()
        .filter_map(|j| j.spec.pipeline.as_deref())
        .collect::<std::collections::BTreeSet<_>>();
    if let Some(pipeline) = pipelines.first()
        && pipelines.len() == 1
        && matching.iter().all(|j| j.spec.pipeline.is_some())
    {
        return current(pipeline);
    }
    match matching.as_slice() {
        [] => Err(
            CliError::not_found(format!("You have no job named \"{r}\"."))
                .hint("List your jobs with quark job list, or name the job by its id (j-...)."),
        ),
        [one] => Ok(one.id.clone()),
        many => {
            let mut choices: Vec<_> = pipelines.iter().map(|p| format!("{p}/{r}")).collect();
            choices.extend(many.iter().map(|j| j.id.clone()));
            Err(
                CliError::usage(format!("{} of your jobs are named \"{r}\".", many.len()))
                    .with_violations(
                        many.iter()
                            .map(|j| {
                                Violation::new(
                                    "job",
                                    "ambiguous_name",
                                    format!(
                                        "{} is {} (submitted {})",
                                        j.id,
                                        j.state.as_str(),
                                        j.submitted_at.format("%Y-%m-%d %H:%M UTC")
                                    ),
                                )
                            })
                            .collect(),
                    )
                    .hint(format!("Choose one of {}.", choices.join(", "))),
            )
        }
    }
}

fn current_stage(client: &Client, pipeline: &str, stage: &str) -> Result<String> {
    let view = client.get(&format!("/pipelines/{}", seg(pipeline)))?;
    stage_id(&view["jobs"], pipeline, stage)
}

fn stage_id(jobs: &Value, pipeline: &str, stage: &str) -> Result<String> {
    let job = jobs
        .as_array()
        .into_iter()
        .flatten()
        .find(|j| j["spec"]["name"] == stage);
    job.and_then(|j| j["id"].as_str()).map(str::to_owned).ok_or_else(|| {
        CliError::not_found(format!("Pipeline {pipeline} has no current stage named {stage}."))
            .hint(format!("List its stages with quark pipeline get {pipeline}, or use a job id for an earlier run."))
    })
}

/// Resolves every entry of an `after` list.
pub(crate) fn resolve_jobs(client: &Client, refs: &[String]) -> Result<Vec<String>> {
    refs.iter().map(|r| resolve_job(client, r)).collect()
}

pub(crate) fn job_path(id: &str) -> String {
    format!("/jobs/{}", seg(id))
}

/// The id of a service named by id or name: the server resolves names to the one live service.
pub(crate) fn resolve_service(client: &Client, reference: &str) -> Result<String> {
    if is_id(IdKind::Service, reference) {
        return Ok(reference.to_string());
    }
    let v = client.get(&format!("/services/{}", seg(reference)))?;
    v["id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| CliError::unavailable("The server answered without a service id."))
}

/// Polls until `check` says the wait is over, showing progress to people and state changes to
/// programs on stderr. `check` returns `Some(result)` when done and a status line otherwise.
/// Transient failures while polling do not end the wait; they are reported and retried.
pub(crate) fn poll<T>(
    ctx: &Ctx,
    timeout: Option<Duration>,
    interval: Duration,
    what: &str,
    mut check: impl FnMut() -> Result<std::result::Result<T, String>>,
) -> Result<T> {
    let start = Instant::now();
    let mut progress = Progress::new(ctx);
    let interval = interval.max(Duration::from_millis(200));
    loop {
        match check() {
            Ok(Ok(done)) => {
                progress.clear();
                return Ok(done);
            }
            Ok(Err(status)) => progress.update(&status, start.elapsed()),
            Err(e) if e.retryable || e.exit == quark_model::exit::UNAVAILABLE => {
                progress.update(
                    &format!(
                        "{what}: the server did not answer ({}); still waiting",
                        e.message
                    ),
                    start.elapsed(),
                );
            }
            Err(e) => {
                progress.clear();
                return Err(e);
            }
        }
        let mut sleep = interval;
        if let Some(t) = timeout {
            let elapsed = start.elapsed();
            if elapsed >= t {
                progress.clear();
                return Err(CliError::timeout(format!(
                    "{what} did not finish within {}.",
                    crate::output::short_duration(t.as_secs())
                ))
                .hint("Nothing was cancelled. Run the same wait again to keep waiting."));
            }
            sleep = sleep.min(t - elapsed);
        }
        std::thread::sleep(sleep);
    }
}

/// A one-line status on stderr: redrawn in place on a terminal, printed once per change
/// otherwise, so a log of state changes is all a program sees.
pub(crate) struct Progress {
    tty: bool,
    last: String,
    frame: usize,
    drawn: bool,
}

impl Progress {
    pub(crate) fn new(ctx: &Ctx) -> Progress {
        Progress {
            tty: ctx.out.stderr_tty,
            last: String::new(),
            frame: 0,
            drawn: false,
        }
    }

    pub(crate) fn update(&mut self, status: &str, elapsed: Duration) {
        let mut err = std::io::stderr().lock();
        if self.tty {
            const FRAMES: [&str; 4] = ["-", "\\", "|", "/"];
            self.frame = (self.frame + 1) % FRAMES.len();
            let _ = write!(
                err,
                "\r\x1b[2K{} {status} ({})",
                FRAMES[self.frame],
                crate::output::short_duration(elapsed.as_secs())
            );
            let _ = err.flush();
            self.drawn = true;
        } else if status != self.last {
            let _ = writeln!(err, "{status}");
        }
        self.last = status.to_string();
    }

    pub(crate) fn clear(&mut self) {
        if self.tty && self.drawn {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[2K");
            let _ = err.flush();
            self.drawn = false;
        }
    }
}

/// How copying a stream to stdout ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Piped {
    /// The server closed the stream: there is no more to read.
    Ended,
    /// The connection broke off part way; the caller decides whether to reconnect.
    Broke,
    /// Nobody reads stdout any more (`quark job logs -f | head`). Nothing is left to do: a
    /// caller that follows must stop here, or it reconnects for a reader that is gone.
    Unread,
}

/// Copies a text stream (logs) to stdout as it arrives.
pub(crate) fn pipe_stream(resp: reqwest::blocking::Response) -> Result<Piped> {
    copy_stream(resp).map(|(how, _)| how)
}

/// [`pipe_stream`], and how many bytes it wrote.
pub(crate) fn copy_stream(mut resp: reqwest::blocking::Response) -> Result<(Piped, u64)> {
    let mut out = std::io::stdout().lock();
    let mut buf = [0u8; 16 * 1024];
    let mut written = 0u64;
    loop {
        use std::io::Read;
        match resp.read(&mut buf) {
            Ok(0) => return Ok((Piped::Ended, written)),
            Ok(n) => {
                if let Err(e) = out.write_all(&buf[..n]).and_then(|()| out.flush()) {
                    if e.kind() == std::io::ErrorKind::BrokenPipe {
                        return Ok((Piped::Unread, written));
                    }
                    return Err(CliError::local(format!("Could not write to stdout: {e}.")));
                }
                written += n as u64;
            }
            Err(_) => return Ok((Piped::Broke, written)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_shares_one_stage_but_distinct_pipelines_and_standalone_jobs_do_not() {
        let job = |id, pipeline: Option<&str>| -> Job {
            parse(&serde_json::json!({
                "id": id, "owner":"ada", "state":"succeeded", "submitted_at":"2026-01-01T00:00:00Z",
                "max_runtime":60, "attempt":1, "cu":{"rate":1,"used":0,"reserved":0},
                "spec":{"name":"train","pipeline":pipeline,"image":"ada/train:1","resources":{"cpu":"1","memory":"1Gi"}}
            })).unwrap()
        };
        let mut jobs = vec![job("j-old", Some("moons")), job("j-now", Some("moons"))];
        assert_eq!(
            resolve_name("train", &jobs, |p| {
                assert_eq!(p, "moons");
                Ok("j-now".into())
            })
            .unwrap(),
            "j-now"
        );
        for pipeline in [Some("stars"), None] {
            jobs.push(job("j-other", pipeline));
            let error = resolve_name("train", &jobs, |_| panic!("ambiguous")).unwrap_err();
            let hint = error.hint.unwrap();
            assert!(hint.contains("moons/train") && hint.contains("j-other"));
            assert_eq!(hint.contains("stars/train"), pipeline.is_some());
            jobs.pop();
        }
    }

    #[test]
    fn a_removed_stage_does_not_fall_back_to_history() {
        let jobs = serde_json::json!([{"id": "j-current", "spec": {"name": "train"}}]);
        assert_eq!(stage_id(&jobs, "moons", "train").unwrap(), "j-current");
        assert_eq!(
            stage_id(&jobs, "moons", "prep").unwrap_err().exit,
            quark_model::exit::NOT_FOUND
        );
    }
}
