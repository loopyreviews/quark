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

pub fn run(ctx: &Ctx, command: Command) -> Result<i32> {
    match command {
        Command::Auth(a) => auth::run(ctx, a.command),
        Command::Whoami(_) => auth::whoami(ctx),
        Command::Token(a) => auth::token(ctx, a.command),
        Command::Context(a) => auth::context(ctx, a.command),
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

/// The id of a job named by id or by name. A name that several of the caller's jobs share is
/// refused with the list of them, because acting on the wrong one cannot be undone.
///
/// Within one pipeline a name is a stage, and the newest job of that name holds the stage: the
/// ones before it were replaced by a retry or by a new apply, which is how the server reads the
/// pipeline too. Jobs that share a name inside one pipeline are therefore not ambiguous, and a
/// pipeline that was run again still answers to `quark job logs train`.
pub(crate) fn resolve_job(client: &Client, reference: &str) -> Result<String> {
    let r = reference.trim();
    if is_id(IdKind::Job, r) {
        return Ok(r.to_string());
    }
    if r.is_empty() {
        return Err(CliError::usage("A job id or name is required."));
    }
    let page = client.list(
        Call::get("/jobs").query("name", r),
        Some(quark_model::PAGE_MAX as usize),
        None,
    )?;
    let jobs: Vec<Job> = parse(&page["items"]).unwrap_or_default();
    let matching: Vec<&Job> = jobs.iter().filter(|j| j.spec.name == r).collect();
    match matching.as_slice() {
        [] => Err(
            CliError::not_found(format!("You have no job named \"{r}\"."))
                .hint("List your jobs with quark job list, or name the job by its id (j-...)."),
        ),
        [one] => Ok(one.id.clone()),
        many if many[0].spec.pipeline.is_some()
            && many
                .iter()
                .all(|j| j.spec.pipeline == many[0].spec.pipeline) =>
        {
            let newest = many
                .iter()
                .max_by(|a, b| (a.submitted_at, &a.id).cmp(&(b.submitted_at, &b.id)));
            Ok(newest.map(|j| j.id.clone()).unwrap_or_default())
        }
        many => Err(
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
                .hint("Name the job by its id."),
        ),
    }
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
