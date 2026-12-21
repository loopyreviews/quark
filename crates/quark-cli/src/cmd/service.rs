//! `quark service`.

use std::time::Duration;

use quark_model::{Expose, Service, ServicePatch, ServiceState, exit};
use reqwest::Method;
use serde_json::{Value, json};

use super::{Piped, done, list_limit, pipe_stream, poll, show};
use crate::Ctx;
use crate::cli::{ServiceCreateArgs, ServiceExposeArgs, ServiceSub, ServiceUpdateArgs};
use crate::client::{Call, Client, idempotency_key, seg};
use crate::error::{CliError, Result};
use crate::input::{confirm, key_value, read_secret_stdin};
use crate::output::{Format, parse, print_stdout};
use crate::{render, spec};

fn path(s: &str) -> String {
    format!("/services/{}", seg(s))
}

pub fn run(ctx: &Ctx, cmd: ServiceSub) -> Result<i32> {
    match cmd {
        ServiceSub::Create(a) => create(ctx, a),
        ServiceSub::List(a) => {
            for s in &a.state {
                s.parse::<ServiceState>()
                    .map_err(|e| CliError::usage(format!("--state: {e}.")))?;
            }
            let c = ctx.authed()?;
            let mut call = Call::get("/services")
                .query_opt("pipeline", a.pipeline.as_deref())
                .query_opt("user", a.user.as_deref())
                .flag("all", a.all);
            for s in &a.state {
                call = call.query("state", s);
            }
            let v = c.list(call, list_limit(ctx, &a.list), a.list.cursor.clone())?;
            show(ctx, &v, render::services)
        }
        ServiceSub::Get(a) => {
            let c = ctx.authed()?;
            show(ctx, &c.get(&path(&a.service))?, render::service)
        }
        ServiceSub::Logs(a) => {
            let c = ctx.authed()?;
            let call = Call::get(format!("{}/logs", path(&a.service)))
                .flag("follow", a.follow)
                .query_opt("tail", a.tail)
                .query_opt("since", a.since.map(|d| d.secs()))
                .query_opt("replica", a.replica)
                .flag("timestamps", a.timestamps);
            let resp = c.stream(call)?;
            if pipe_stream(resp)? == Piped::Broke {
                return Err(CliError::unavailable("The log stream broke off.").hint(
                    "Run the command again; with --follow add --tail 0 to see only new lines.",
                ));
            }
            Ok(exit::OK)
        }
        ServiceSub::Events(a) => {
            let c = ctx.authed()?;
            show(
                ctx,
                &c.get(&format!("{}/events", path(&a.service)))?,
                render::events,
            )
        }
        ServiceSub::Update(a) => update(ctx, a),
        ServiceSub::Scale(a) => {
            let c = ctx.authed()?;
            let current: Service = parse(&c.get(&path(&a.service))?)?;
            let patch = ServicePatch {
                replicas: Some(a.replicas),
                ..Default::default()
            };
            send_patch(ctx, &c, &current, patch, a.dry_run)
        }
        ServiceSub::Stop(a) => action(ctx, &a.service, "stop"),
        ServiceSub::Start(a) => action(ctx, &a.service, "start"),
        ServiceSub::Restart(a) => action(ctx, &a.service, "restart"),
        ServiceSub::Extend(a) => {
            let c = ctx.authed()?;
            let v = c.send(
                Call::new(Method::PATCH, path(&a.service))
                    .json(json!({"extend": a.duration.secs()})),
            )?;
            show(ctx, &v, render::service)
        }
        ServiceSub::Expose(a) => expose(ctx, a),
        ServiceSub::Url(a) => {
            let c = ctx.authed()?;
            let v = c.get(&path(&a.service))?;
            let urls = render::urls(&v, a.public, a.private)?;
            if urls.is_empty() {
                return Err(CliError::not_found(format!(
                    "Service {} has no {}URL.",
                    a.service,
                    if a.public { "public " } else if a.private { "private " } else { "" }
                ))
                .hint("Check the gateway settings. Only for requested sharing, use quark service expose with --public and password access."));
            }
            match super::url_format(ctx) {
                Format::Json | Format::Yaml => {
                    let list: Vec<&Value> = v["urls"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter(|u| {
                                    u["url"]
                                        .as_str()
                                        .is_some_and(|s| urls.iter().any(|x| x == s))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    ctx.out.emit(&json!(list), |_| Ok(String::new()))?;
                }
                _ => print_stdout(&urls.iter().map(|u| format!("{u}\n")).collect::<String>())?,
            }
            Ok(exit::OK)
        }
        ServiceSub::Wait(a) => {
            let c = ctx.authed()?;
            wait_running(
                ctx,
                &c,
                &a.service,
                a.wait.timeout.map(|d| Duration::from_secs(d.secs())),
                Duration::from_secs(a.wait.interval.secs()),
            )
        }
        ServiceSub::Delete(a) => {
            let c = ctx.authed()?;
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!("Delete service {}?", a.service),
            )?;
            c.send(
                Call::new(Method::DELETE, path(&a.service))
                    .action(format!("delete the service {}", a.service)),
            )?;
            done(ctx, &format!("Deleted service {}.", a.service), &a.service)
        }
    }
}

fn action(ctx: &Ctx, service: &str, verb: &str) -> Result<i32> {
    let c = ctx.authed()?;
    let v = c.send(
        Call::post(format!("{}/{verb}", path(service)))
            .action(format!("{verb} the service {service}")),
    )?;
    show(ctx, &v, render::service)
}

fn create(ctx: &Ctx, a: ServiceCreateArgs) -> Result<i32> {
    let s = spec::service_spec(&a.spec)?;
    let c = ctx.authed()?;
    let body = serde_json::to_value(&s)
        .map_err(|e| CliError::local(format!("Could not encode the spec: {e}.")))?;
    if a.dry_run {
        let v = c.send(Call::post("/services").query("dry_run", "true").json(body))?;
        return show(ctx, &v, render::estimate);
    }
    let key = idempotency_key(a.write.idempotency_key.as_deref())?;
    let v = c.send(
        Call::post("/services")
            .json(body)
            .key(Some(key))
            .action(format!("create the service {}", s.name)),
    )?;
    if a.wait {
        let svc: Service = parse(&v)?;
        ctx.out
            .status(&format!("Created service {} ({}).", svc.id, svc.spec.name));
        return wait_running(
            ctx,
            &c,
            &svc.id,
            a.timeout.map(|d| Duration::from_secs(d.secs())),
            Duration::from_secs(2),
        );
    }
    super::show_created(ctx, v, "Service", render::service)
}

fn update(ctx: &Ctx, a: ServiceUpdateArgs) -> Result<i32> {
    let c = ctx.authed()?;
    let current: Service = parse(&c.get(&path(&a.service))?)?;
    let mut patch = ServicePatch {
        image: a.image.clone(),
        replicas: a.replicas,
        extend: a.extend,
        ..Default::default()
    };
    if a.cpu.is_some() || a.memory.is_some() || a.gpu.is_some() {
        let mut r = current.spec.resources;
        if let Some(cpu) = a.cpu {
            r.cpu = cpu;
        }
        if let Some(m) = a.memory {
            r.memory = m;
        }
        if let Some(g) = a.gpu {
            r.gpu = g;
        }
        patch.resources = Some(r);
    }
    if !a.env.is_empty() || !a.unset_env.is_empty() {
        let mut env = current.spec.env.clone();
        for e in &a.env {
            let (k, v) = key_value(e, "--env")?;
            env.insert(k, v);
        }
        for k in &a.unset_env {
            if env.remove(k).is_none() {
                ctx.out
                    .warn(&format!("{k} was not set on {}.", current.spec.name));
            }
        }
        patch.env = Some(env);
    }
    if a.persistent {
        patch.persistent = Some(true);
    } else if a.temporary {
        patch.persistent = Some(false);
    }
    if patch == ServicePatch::default() {
        return Err(CliError::usage(
            "Nothing to change: pass at least one of --image, --replicas, --cpu, --memory, --gpu, --env, --unset-env, --extend, --persistent or --temporary.",
        ));
    }
    send_patch(ctx, &c, &current, patch, a.dry_run)
}

/// Sends a patch, or with `dry_run` asks the server what the change would cost and shows that.
fn send_patch(
    ctx: &Ctx,
    c: &Client,
    current: &Service,
    patch: ServicePatch,
    dry_run: bool,
) -> Result<i32> {
    let body = serde_json::to_value(&patch)
        .map_err(|e| CliError::local(format!("Could not encode the change: {e}.")))?;
    if dry_run {
        // The server estimates the change against what the service already holds, so scaling
        // up by one replica is charged as one replica, not as a second service.
        let estimate = c.send(
            Call::new(Method::PATCH, path(&current.id))
                .query("dry_run", "true")
                .json(body.clone()),
        )?;
        let v = json!({"service": current.id, "patch": body, "estimate": estimate});
        let color = ctx.out.color;
        ctx.out.emit(&v, |v| {
            Ok(format!(
                "Would change {} with:\n{}\n{}",
                current.spec.name,
                crate::output::to_yaml(&v["patch"]),
                render::estimate(color, &v["estimate"])?
            ))
        })?;
        return Ok(exit::OK);
    }
    let v = c.send(Call::new(Method::PATCH, path(&current.id)).json(body))?;
    show(ctx, &v, render::service)
}

fn expose(ctx: &Ctx, a: ServiceExposeArgs) -> Result<i32> {
    let c = ctx.authed()?;
    let current: Service = parse(&c.get(&path(&a.service))?)?;
    let mut e: Expose = current.spec.expose.clone();
    if a.public {
        e.public = true;
    }
    if a.private {
        e.public = false;
        e.hostname = None;
    }
    if let Some(h) = &a.hostname {
        e.hostname = Some(h.clone());
    }
    let secret_name = if a.password_stdin {
        Some(
            a.password_secret
                .clone()
                .unwrap_or_else(|| format!("{}-password", current.spec.name)),
        )
    } else {
        a.password_secret.clone()
    };
    let access_mode = if a.password_stdin && a.access.is_none() {
        Some(crate::cli::AccessArg::Password)
    } else {
        a.access
    };
    if let Some(acc) = spec::access_value(access_mode, &a.allow_users, secret_name.as_deref())? {
        e.access = serde_json::from_value(acc)
            .map_err(|err| CliError::local(format!("Could not build the access rule: {err}.")))?;
    }
    if e == current.spec.expose && !a.password_stdin {
        return Err(CliError::usage(
            "Nothing to change: pass --public, --private, --hostname, --access, --allow-user or --password-secret.",
        ));
    }
    // Store the password before pointing the service at it, so the service never refers to a
    // secret that does not exist yet.
    if a.password_stdin {
        let name = secret_name.clone().unwrap_or_default();
        if a.dry_run {
            ctx.out
                .note(&format!("Would store the password in the secret {name}."));
        } else {
            let value = read_secret_stdin(&ctx.out, "password", false)?;
            if value.is_empty() {
                return Err(CliError::usage("The password on stdin is empty."));
            }
            c.send(
                Call::new(Method::PUT, format!("/secrets/{}", seg(&name)))
                    .json(json!({ "value": value })),
            )?;
            ctx.out
                .note(&format!("Stored the password in the secret {name}."));
        }
    }
    let patch = ServicePatch {
        expose: Some(e),
        ..Default::default()
    };
    send_patch(ctx, &c, &current, patch, a.dry_run)
}

/// Waits until a service is running. Stopped, expired, suspended and failed end the wait badly.
pub fn wait_running(
    ctx: &Ctx,
    c: &Client,
    service: &str,
    timeout: Option<Duration>,
    interval: Duration,
) -> Result<i32> {
    let result = poll(
        ctx,
        timeout,
        interval,
        &format!("Service {service}"),
        || {
            let v = c.get(&path(service))?;
            let s: Service = parse(&v)?;
            Ok(match s.state {
                ServiceState::Running => Ok((v, s)),
                ServiceState::Deploying | ServiceState::Degraded => Err(format!(
                    "{} ({}): {}, {}/{} ready",
                    s.id,
                    s.spec.name,
                    s.state.as_str(),
                    s.ready_replicas,
                    s.spec.replicas
                )),
                _ => Ok((v, s)),
            })
        },
    )?;
    let (v, s) = result;
    super::show_created(ctx, v, "Service", render::service)?;
    if s.state == ServiceState::Running {
        return Ok(exit::OK);
    }
    let why = s.message.clone().or(s.reason.clone()).unwrap_or_default();
    let hint = match s.state {
        ServiceState::Stopped => format!("Start it with quark service start {}.", s.id),
        ServiceState::Suspended => "Its owner ran out of compute units; it restarts when the window rolls over (quark usage).".into(),
        ServiceState::Expired => "Its lifetime ran out. Create it again, with a longer --ttl or --persistent.".into(),
        _ => format!("Read its logs and events: quark service logs {} and quark service events {}.", s.id, s.id),
    };
    Err(CliError::workload_failed(format!(
        "Service {} ({}) is {}{}",
        s.id,
        s.spec.name,
        s.state.as_str(),
        if why.is_empty() {
            ".".into()
        } else {
            format!(": {why}")
        }
    ))
    .hint(hint))
}
