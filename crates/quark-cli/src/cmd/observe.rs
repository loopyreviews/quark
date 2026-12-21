//! `quark dashboard`, `quark metrics` and `quark control`.

use chrono::Utc;
use quark_model::{
    Chart, ChartKind, ControlAction, ControlSpec, DashboardSpec, DashboardTarget, DurationSecs,
    Expose, MetricQuery, exit,
};
use reqwest::Method;
use serde_json::Value;

use super::{done, resolve_job, resolve_service, show};
use crate::Ctx;
use crate::cli::{ControlAccessArg, ControlActionArg, ControlSub, DashboardSub, MetricsSub};
use crate::client::{Call, Client, idempotency_key, seg};
use crate::error::{CliError, Result};
use crate::input::{confirm, decode, read_document};
use crate::output::{Format, print_stdout};
use crate::{render, spec};

fn dpath(d: &str) -> String {
    format!("/dashboards/{}", seg(d))
}

fn cpath(c: &str) -> String {
    format!("/controls/{}", seg(c))
}

/// `title=Loss;query=...;kind=gauge;unit=s;legend={{worker}};width=12`
pub fn parse_chart(raw: &str) -> Result<Chart> {
    let mut chart = Chart {
        title: String::new(),
        query: String::new(),
        kind: ChartKind::Timeseries,
        unit: None,
        legend: None,
        width: None,
    };
    for part in raw.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let Some((k, v)) = part.split_once('=') else {
            return Err(CliError::usage(format!(
                "--chart parts are key=value separated by ';'; \"{part}\" is not."
            )));
        };
        let v = v.trim().to_string();
        match k.trim() {
            "title" => chart.title = v,
            "query" => chart.query = v,
            "kind" => {
                chart.kind = serde_json::from_value(Value::String(v.clone())).map_err(|_| {
                    CliError::usage(format!(
                        "--chart kind \"{v}\" is not timeseries, stat, gauge, bar or table."
                    ))
                })?
            }
            "unit" => chart.unit = Some(v),
            "legend" => chart.legend = Some(v),
            "width" => {
                chart.width = Some(v.parse().map_err(|_| {
                    CliError::usage(format!(
                        "--chart width \"{v}\" is not a number from 1 to 24."
                    ))
                })?)
            }
            other => {
                return Err(CliError::usage(format!(
                    "--chart does not know \"{other}\"; use title, query, kind, unit, legend or width."
                )));
            }
        }
    }
    if chart.title.is_empty() || chart.query.is_empty() {
        return Err(CliError::usage(format!(
            "--chart \"{raw}\" needs both title= and query=."
        )));
    }
    Ok(chart)
}

pub fn dashboard(ctx: &Ctx, cmd: DashboardSub) -> Result<i32> {
    match cmd {
        DashboardSub::Create(a) => {
            let c = ctx.authed()?;
            let mut s: DashboardSpec = match &a.file {
                Some(f) => decode(read_document(f)?, "The dashboard spec")?,
                None => DashboardSpec {
                    name: String::new(),
                    title: None,
                    target: DashboardTarget::default(),
                    charts: Vec::new(),
                },
            };
            if let Some(n) = &a.name {
                s.name = n.clone();
            }
            if a.title.is_some() {
                s.title = a.title.clone();
            }
            if let Some(j) = &a.job {
                s.target.job = Some(j.clone());
            }
            if let Some(sv) = &a.service {
                s.target.service = Some(sv.clone());
            }
            if let Some(p) = &a.pipeline {
                s.target.pipeline = Some(p.clone());
            }
            if !a.charts.is_empty() {
                s.charts = a
                    .charts
                    .iter()
                    .map(|c| parse_chart(c))
                    .collect::<Result<_>>()?;
            }
            if s.name.is_empty() {
                return Err(CliError::usage(
                    "A dashboard needs --name (or name in the -f file).",
                ));
            }
            let v = s.validate();
            if !v.is_empty() {
                return Err(spec::violations_error(v)
                    .hint("Add charts with --chart 'title=...;query=...'."));
            }
            // Outside a manifest the target must be ids.
            if let Some(j) = &s.target.job {
                s.target.job = Some(resolve_job(&c, j)?);
            }
            if let Some(sv) = &s.target.service {
                s.target.service = Some(resolve_service(&c, sv)?);
            }
            let key = idempotency_key(a.write.idempotency_key.as_deref())?;
            let body = serde_json::to_value(&s)
                .map_err(|e| CliError::local(format!("Could not encode the dashboard: {e}.")))?;
            let v = c.send(
                Call::post("/dashboards")
                    .json(body)
                    .key(Some(key))
                    .action(format!("create the dashboard {}", s.name)),
            )?;
            show(ctx, &v, render::dashboard)
        }
        DashboardSub::List => {
            let c = ctx.authed()?;
            show(ctx, &c.get("/dashboards")?, render::dashboards)
        }
        DashboardSub::Get(a) => {
            let c = ctx.authed()?;
            show(ctx, &c.get(&dpath(&a.dashboard))?, render::dashboard)
        }
        DashboardSub::Update(a) => {
            let c = ctx.authed()?;
            let mut s: DashboardSpec = decode(read_document(&a.file)?, "The dashboard spec")?;
            let v = s.validate();
            if !v.is_empty() {
                return Err(spec::violations_error(v));
            }
            if let Some(j) = &s.target.job {
                s.target.job = Some(resolve_job(&c, j)?);
            }
            let body = serde_json::to_value(&s)
                .map_err(|e| CliError::local(format!("Could not encode the dashboard: {e}.")))?;
            let v = c.send(Call::new(Method::PUT, dpath(&a.dashboard)).json(body))?;
            show(ctx, &v, render::dashboard)
        }
        DashboardSub::Delete(a) => {
            let c = ctx.authed()?;
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!("Delete dashboard {}?", a.dashboard),
            )?;
            c.send(
                Call::new(Method::DELETE, dpath(&a.dashboard))
                    .action(format!("delete the dashboard {}", a.dashboard)),
            )?;
            done(
                ctx,
                &format!("Deleted dashboard {}.", a.dashboard),
                &a.dashboard,
            )
        }
        DashboardSub::Url(a) => {
            let c = ctx.authed()?;
            let v = c.get(&dpath(&a.dashboard))?;
            let raw = if a.embed {
                v["embed_path"].as_str()
            } else {
                v["url"].as_str()
            }
            .unwrap_or("");
            if raw.is_empty() {
                return Err(CliError::api(
                    quark_model::ErrorCode::NotConfigured,
                    "This dashboard has no embedded view: Grafana is off on this server.",
                ));
            }
            print_url(ctx, &c, raw)
        }
    }
}

/// Prints an address the API gave, made absolute against the server's base when it is a path.
fn print_url(ctx: &Ctx, c: &Client, raw: &str) -> Result<i32> {
    let url = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("{}/{}", c.base, raw.trim_start_matches('/'))
    };
    match super::url_format(ctx) {
        Format::Json | Format::Yaml => ctx.out.emit(&Value::String(url), |_| Ok(String::new()))?,
        _ => print_stdout(&format!("{url}\n"))?,
    }
    Ok(exit::OK)
}

pub fn metrics(ctx: &Ctx, cmd: MetricsSub) -> Result<i32> {
    let MetricsSub::Query(a) = cmd;
    if a.query.trim().is_empty() {
        return Err(CliError::usage("The query is empty."));
    }
    let (start, end) = match (a.since, a.start, a.end) {
        (Some(d), _, _) => {
            let end = Utc::now();
            (
                Some(end - chrono::Duration::seconds(d.secs() as i64)),
                Some(end),
            )
        }
        (None, Some(s), Some(e)) => {
            if e <= s {
                return Err(CliError::usage("--end must be after --start."));
            }
            (Some(s), Some(e))
        }
        _ => (None, None),
    };
    let step = match (a.step, start, end) {
        (Some(s), _, _) => Some(s),
        // About a hundred points, never finer than a second.
        (None, Some(s), Some(e)) => Some(DurationSecs(((e - s).num_seconds() / 100).max(1) as u64)),
        _ => None,
    };
    let q = MetricQuery {
        query: a.query.clone(),
        start,
        end,
        step,
    };
    let c = ctx.authed()?;
    let job = a.job.as_deref().map(|j| resolve_job(&c, j)).transpose()?;
    let body = serde_json::to_value(&q)
        .map_err(|e| CliError::local(format!("Could not encode the query: {e}.")))?;
    let v = c.send(
        Call::post("/metrics/query")
            .query_opt("job", job.as_deref())
            .query_opt("service", a.service.as_deref())
            .query_opt("pipeline", a.pipeline.as_deref())
            .json(body),
    )?;
    show(ctx, &v, render::metric_result)
}

pub fn control(ctx: &Ctx, cmd: ControlSub) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd {
        ControlSub::Create(a) => {
            let mut s: ControlSpec = match &a.file {
                Some(f) => decode(read_document(f)?, "The control spec")?,
                None => ControlSpec {
                    name: String::new(),
                    title: None,
                    jobs: Vec::new(),
                    services: Vec::new(),
                    actions: Vec::new(),
                    expose: Expose::default(),
                    ttl: None,
                },
            };
            if let Some(n) = &a.name {
                s.name = n.clone();
            }
            if a.title.is_some() {
                s.title = a.title.clone();
            }
            if !a.jobs.is_empty() {
                s.jobs = a.jobs.clone();
            }
            if !a.services.is_empty() {
                s.services = a.services.clone();
            }
            if !a.actions.is_empty() {
                s.actions = a
                    .actions
                    .iter()
                    .map(|x| match x {
                        ControlActionArg::Start => ControlAction::Start,
                        ControlActionArg::Stop => ControlAction::Stop,
                        ControlActionArg::Restart => ControlAction::Restart,
                        ControlActionArg::Logs => ControlAction::Logs,
                    })
                    .collect();
            }
            if a.public {
                s.expose.public = true;
            }
            if a.hostname.is_some() {
                s.expose.hostname = a.hostname.clone();
            }
            let access = a.access.map(|x| match x {
                ControlAccessArg::Quark => crate::cli::AccessArg::Quark,
                ControlAccessArg::Password => crate::cli::AccessArg::Password,
            });
            if let Some(acc) =
                spec::access_value(access, &a.allow_users, a.password_secret.as_deref())?
            {
                s.expose.access = serde_json::from_value(acc).map_err(|e| {
                    CliError::local(format!("Could not build the access rule: {e}."))
                })?;
            }
            if a.ttl.is_some() {
                s.ttl = a.ttl;
            }
            if s.name.is_empty() {
                return Err(CliError::usage(
                    "A control needs --name (or name in the -f file).",
                ));
            }
            let v = s.validate();
            if !v.is_empty() {
                return Err(spec::violations_error(v).hint("Name targets with --job and --service, and protect it with --access quark or --access password."));
            }
            s.jobs = s
                .jobs
                .iter()
                .map(|j| resolve_job(&c, j))
                .collect::<Result<_>>()?;
            s.services = s
                .services
                .iter()
                .map(|x| resolve_service(&c, x))
                .collect::<Result<_>>()?;
            let key = idempotency_key(a.write.idempotency_key.as_deref())?;
            let body = serde_json::to_value(&s)
                .map_err(|e| CliError::local(format!("Could not encode the control: {e}.")))?;
            let v = c.send(
                Call::post("/controls")
                    .json(body)
                    .key(Some(key))
                    .action(format!("create the control {}", s.name)),
            )?;
            super::show_created(ctx, v, "Control", render::control)
        }
        ControlSub::List(a) => show(
            ctx,
            &c.send(Call::get("/controls").flag("all", a.all))?,
            render::controls,
        ),
        ControlSub::Get(a) => show(ctx, &c.get(&cpath(&a.control))?, render::control),
        ControlSub::Delete(a) => {
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!("Delete control {}?", a.control),
            )?;
            c.send(
                Call::new(Method::DELETE, cpath(&a.control))
                    .action(format!("delete the control {}", a.control)),
            )?;
            done(ctx, &format!("Deleted control {}.", a.control), &a.control)
        }
        ControlSub::Url(a) => {
            let v = c.get(&cpath(&a.control))?;
            let urls: Vec<String> = v["urls"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|u| u["url"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if urls.is_empty() {
                return Err(CliError::not_found(format!("Control {} has no gateway URL.", a.control))
                    .hint("Check the private gateway settings. Only for requested sharing, create a password-protected control with --public."));
            }
            match super::url_format(ctx) {
                Format::Json | Format::Yaml => ctx.out.emit(&v["urls"], |_| Ok(String::new()))?,
                _ => print_stdout(&urls.iter().map(|u| format!("{u}\n")).collect::<String>())?,
            }
            Ok(exit::OK)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_from_flags() {
        let c = parse_chart("title=Loss;query=avg(loss{quark_id=\"$job\"});kind=gauge;width=6")
            .unwrap();
        assert_eq!(c.title, "Loss");
        assert_eq!(c.query, "avg(loss{quark_id=\"$job\"})");
        assert_eq!(c.kind, ChartKind::Gauge);
        assert_eq!(c.width, Some(6));
        assert!(parse_chart("title=x").is_err());
        assert!(parse_chart("title=x;query=y;colour=red").is_err());
        assert!(parse_chart("title=x;query=y;kind=pie").is_err());
    }
}
