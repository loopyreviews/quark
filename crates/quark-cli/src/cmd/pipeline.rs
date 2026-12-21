//! `quark apply` and `quark pipeline`.

use std::time::Duration;

use quark_model::{Applied, Manifest, Pipeline, Plan, Violation, exit};
use reqwest::Method;

use super::{done, list_limit, poll, show};
use crate::Ctx;
use crate::cli::{ApplyArgs, JobWaitTarget, PipelineSub};
use crate::client::{Call, Client, idempotency_key, seg};
use crate::error::{CliError, Result};
use crate::input::{confirm, decode, read_document};
use crate::output::parse;
use crate::render;

fn path(name: &str) -> String {
    format!("/pipelines/{}", seg(name))
}

/// Everything wrong with a manifest that can be seen without the server: its shape, its specs,
/// duplicate names and dependency cycles. Fields are prefixed with their place in the manifest.
pub fn check_manifest(m: &Manifest) -> Vec<Violation> {
    let mut out = m.validate();
    // External dependencies use an id or an explicit pipeline/stage.
    let names: std::collections::BTreeSet<&str> = m.jobs.iter().map(|j| j.name.as_str()).collect();
    for (i, j) in m.jobs.iter().enumerate() {
        for (k, a) in j.after.iter().enumerate() {
            if !names.contains(a.as_str())
                && !a.contains('/')
                && !quark_model::ids::is_id(quark_model::ids::IdKind::Job, a)
            {
                out.push(Violation::new(
                    format!("jobs[{i}].after[{k}]"),
                    "unknown_job",
                    format!("\"{a}\" must be a job in this manifest, a pipeline/stage or a job id (j-...)."),
                ));
            }
        }
    }
    for (i, j) in m.jobs.iter().enumerate() {
        out.extend(
            j.validate()
                .into_iter()
                .map(|v| v.under(&format!("jobs[{i}]"))),
        );
    }
    for (i, s) in m.services.iter().enumerate() {
        out.extend(
            s.validate()
                .into_iter()
                .map(|v| v.under(&format!("services[{i}]"))),
        );
    }
    for (i, d) in m.dashboards.iter().enumerate() {
        out.extend(
            d.validate()
                .into_iter()
                .map(|v| v.under(&format!("dashboards[{i}]"))),
        );
    }
    for (i, c) in m.controls.iter().enumerate() {
        out.extend(
            c.validate()
                .into_iter()
                .map(|v| v.under(&format!("controls[{i}]"))),
        );
    }
    out
}

pub fn apply(ctx: &Ctx, a: ApplyArgs) -> Result<i32> {
    let doc = read_document(&a.file)?;
    let mut manifest: Manifest = decode(doc, "The manifest")?;
    let violations = check_manifest(&manifest);
    if !violations.is_empty() {
        return Err(CliError::validation(violations)
            .hint("Fix the fields named; quark explain manifest lists them."));
    }
    let c = ctx.authed()?;
    // Leave local references for the server to bind atomically. References to existing
    // jobs use the same disambiguation as a standalone submit, control or dashboard.
    let local: std::collections::BTreeSet<_> =
        manifest.jobs.iter().map(|j| j.name.clone()).collect();
    for reference in manifest
        .jobs
        .iter_mut()
        .flat_map(|j| &mut j.after)
        .chain(manifest.controls.iter_mut().flat_map(|c| &mut c.jobs))
        .chain(
            manifest
                .dashboards
                .iter_mut()
                .filter_map(|d| d.target.job.as_mut()),
        )
    {
        if !local.contains(reference) {
            *reference = super::resolve_job(&c, reference)?;
        }
    }
    let body = serde_json::to_value(&manifest)
        .map_err(|e| CliError::local(format!("Could not encode the manifest: {e}.")))?;
    if a.dry_run {
        let v = c.send(
            Call::post("/apply")
                .query("dry_run", "true")
                .flag("replace", a.replace)
                .json(body),
        )?;
        show(ctx, &v, render::plan)?;
        let plan: Plan = parse(&v)?;
        if !plan.ok {
            return Err(CliError::from(quark_model::ApiError::validation(plan.violations.clone()))
                .hint("The manifest would be refused; fix the fields named and run the dry run again."));
        }
        return Ok(exit::OK);
    }
    let key = idempotency_key(a.write.idempotency_key.as_deref())?;
    let what = manifest
        .pipeline
        .clone()
        .map(|p| format!("apply the pipeline {p}"))
        .unwrap_or_else(|| "apply the manifest".into());
    let v = c.send(
        Call::post("/apply")
            .flag("replace", a.replace)
            .json(body)
            .key(Some(key))
            .action(what),
    )?;
    if !a.wait {
        return super::show_created(ctx, v, "pipeline", render::applied);
    }
    let applied: Applied = parse(&v)?;
    let timeout = a.timeout.map(|d| Duration::from_secs(d.secs()));
    match &applied.pipeline {
        Some(name) => {
            ctx.out.status(&format!(
                "Applied pipeline {name}; waiting for it to finish."
            ));
            wait_pipeline(ctx, &c, name, timeout, Duration::from_secs(3))
        }
        None => {
            if !applied.services.is_empty() || !applied.controls.is_empty() {
                super::show_created(ctx, v, "pipeline", render::applied)?;
            }
            // Without a pipeline name, wait for each job; the first failure decides.
            ctx.out.status(&format!(
                "Applied {} jobs; waiting for them to finish.",
                applied.jobs.len()
            ));
            let mut code = exit::OK;
            for j in &applied.jobs {
                code = super::job::wait_and_report(
                    ctx,
                    &c,
                    &j.id,
                    JobWaitTarget::Finished,
                    timeout,
                    Duration::from_secs(3),
                )?;
            }
            Ok(code)
        }
    }
}

pub fn run(ctx: &Ctx, cmd: PipelineSub) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd {
        PipelineSub::List(l) => {
            let v = c.list(
                Call::get("/pipelines"),
                list_limit(ctx, &l),
                l.cursor.clone(),
            )?;
            show(ctx, &v, render::pipelines)
        }
        PipelineSub::Get(a) => show(ctx, &c.get(&path(&a.name))?, render::pipeline),
        PipelineSub::Cancel(a) => {
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!(
                    "Cancel pipeline {}'s unfinished jobs and stop its services?",
                    a.name
                ),
            )?;
            let v = c.send(
                Call::post(format!("{}/cancel", path(&a.name)))
                    .action(format!("cancel the pipeline {}", a.name)),
            )?;
            show(ctx, &v, render::pipeline)
        }
        PipelineSub::Delete(a) => {
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!("Remove everything pipeline {} created?", a.name),
            )?;
            c.send(
                Call::new(Method::DELETE, path(&a.name))
                    .action(format!("delete the pipeline {}", a.name)),
            )?;
            done(ctx, &format!("Deleted pipeline {}.", a.name), &a.name)
        }
        PipelineSub::Wait(a) => wait_pipeline(
            ctx,
            &c,
            &a.name,
            a.wait.timeout.map(|d| Duration::from_secs(d.secs())),
            Duration::from_secs(a.wait.interval.secs()),
        ),
    }
}

fn wait_pipeline(
    ctx: &Ctx,
    c: &Client,
    name: &str,
    timeout: Option<Duration>,
    interval: Duration,
) -> Result<i32> {
    let (v, p) = poll(ctx, timeout, interval, &format!("Pipeline {name}"), || {
        let v = c.get(&path(name))?;
        let p: Pipeline = parse(&v)?;
        if p.state == "running" {
            let finished = p.jobs.iter().filter(|j| j.state.is_terminal()).count();
            Ok(Err(format!(
                "{name}: running, {finished}/{} jobs finished",
                p.jobs.len()
            )))
        } else {
            Ok(Ok((v, p)))
        }
    })?;
    super::show_created(ctx, v, "pipeline", render::pipeline)?;
    if p.state == "succeeded" {
        return Ok(exit::OK);
    }
    let bad: Vec<String> = p
        .jobs
        .iter()
        .filter(|j| j.state.is_terminal() && j.state != quark_model::JobState::Succeeded)
        .map(|j| format!("{} ({}) {}", j.id, j.spec.name, j.state.as_str()))
        .collect();
    Err(
        CliError::workload_failed(format!("Pipeline {name} ended {}.", p.state))
            .with_violations(
                bad.iter()
                    .map(|b| Violation::new("jobs", "job_failed", b.clone()))
                    .collect(),
            )
            .hint("Read the failed jobs' logs with quark job logs <id>."),
    )
}
