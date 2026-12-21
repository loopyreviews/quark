//! `quark events`, `api`, `doctor`, `version`, `completion`, `explain` and `skills`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::time::Duration;

use quark_model::{Me, ServerInfo, exit};
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::Ctx;
use crate::cli::{
    ApiArgs, CompletionArgs, EventsArgs, ExplainArgs, SkillScope, SkillsInstallArgs, SkillsSub,
    SkillsTargetArgs, VersionArgs,
};
use crate::client::{Body, Call, idempotency_key};
use crate::config::{Config, source_words};
use crate::error::{CliError, Result};
use crate::explain as topics;
use crate::input::{key_value, parse_document, read_source};
use crate::output::{Details, Format, Style, Table, paint, print_stdout, to_json};
use crate::skills::{self, Records, State};
use crate::update;

/// The topics of the change stream, as the server names them.
const TOPICS: &[&str] = &[
    "jobs",
    "services",
    "pipelines",
    "queue",
    "nodes",
    "users",
    "images",
    "registry",
    "secrets",
    "volumes",
    "dashboards",
    "integrations",
    "controls",
    "routes",
    "settings",
];

/// The topic `asked` names: one of [`TOPICS`], also when written without its final `s`
/// (`job` for `jobs`).
fn topic(asked: &str) -> Option<&'static str> {
    TOPICS
        .iter()
        .find(|t| **t == asked || t.strip_suffix('s') == Some(asked))
        .copied()
}

pub fn events(ctx: &Ctx, a: EventsArgs) -> Result<i32> {
    let mut wanted = Vec::new();
    for t in &a.topic {
        let Some(t) = topic(t) else {
            return Err(CliError::usage(format!(
                "\"{t}\" is not a topic; use {}.",
                TOPICS.join(", ")
            )));
        };
        wanted.push(t);
    }
    let c = ctx.authed()?;
    let mut seen: u64 = 0;
    let mut failures: u32 = 0;
    loop {
        let resp = match c.stream(Call::get("/events").header("Accept", "text/event-stream")) {
            Ok(r) => r,
            Err(e) if e.exit == exit::UNAVAILABLE && failures < 10 => {
                failures += 1;
                ctx.out.note(&format!(
                    "The event stream is unavailable; reconnecting ({}).",
                    e.message
                ));
                std::thread::sleep(c.retry.delay(failures));
                continue;
            }
            Err(e) => return Err(e),
        };
        failures = 0;
        for line in BufReader::new(resp).lines() {
            let Ok(line) = line else { break };
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(data.trim()) else {
                continue;
            };
            let topic = v["topic"].as_str().unwrap_or("");
            // `resync` says changes were missed, whatever the topics asked for.
            if !wanted.is_empty() && topic != "resync" && !wanted.contains(&topic) {
                continue;
            }
            print_stdout(&format!("{}\n", to_json(&v)))?;
            seen += 1;
            if a.count.is_some_and(|n| seen >= n) {
                return Ok(exit::OK);
            }
        }
        // The server closed the stream (a restart, a proxy timeout): pick it up again.
        ctx.out.note("The event stream closed; reconnecting.");
        std::thread::sleep(Duration::from_millis(500));
    }
}

pub fn api(ctx: &Ctx, a: ApiArgs) -> Result<i32> {
    let method = Method::from_bytes(a.method.to_ascii_uppercase().as_bytes())
        .ok()
        .filter(|m| {
            [
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
                Method::HEAD,
            ]
            .contains(m)
        })
        .ok_or_else(|| {
            CliError::usage(format!(
                "\"{}\" is not an HTTP method; use GET, POST, PUT, PATCH or DELETE.",
                a.method
            ))
        })?;
    if !a.path.starts_with('/') {
        return Err(CliError::usage(format!(
            "The path must start with /, like /queue; got \"{}\".",
            a.path
        )));
    }
    let r = ctx.resolved()?;
    let c = crate::client::Client::new(&r.server, r.token, ctx.agent().map(str::to_string))?;
    let mut call = Call::new(method.clone(), a.path.clone());
    for q in &a.query {
        let (k, v) = key_value(q, "--query")?;
        call = call.query(&k, v);
    }
    for h in &a.headers {
        let (k, v) = h.split_once(':').ok_or_else(|| {
            CliError::usage(format!("--header takes \"Name: value\"; got \"{h}\"."))
        })?;
        call = call.header(k.trim(), v.trim().to_string());
    }
    if let Some(src) = &a.input {
        let text = read_source(src)?;
        call.body = match parse_document(&text, "The input") {
            Ok(v) => Body::Json(v),
            Err(_) => Body::Raw(text.into_bytes(), "application/octet-stream".into()),
        };
    } else if !a.fields.is_empty() {
        let mut m = Map::new();
        for f in &a.fields {
            let (k, raw) = key_value(f, "--field")?;
            let v = parse_document(&raw, &k).unwrap_or(Value::String(raw.clone()));
            m.insert(k, v);
        }
        call = call.json(Value::Object(m));
    }
    if method == Method::POST {
        call = call.key(Some(idempotency_key(a.write.idempotency_key.as_deref())?));
    }
    let reply = c.send_reply(call.action(format!("{} {}", method, a.path)))?;
    if a.include {
        eprintln!("HTTP {}", reply.status);
        for (k, v) in &reply.headers {
            eprintln!("{}: {}", k, v.to_str().unwrap_or("<binary>"));
        }
    }
    if reply.body.is_empty() {
        return Ok(exit::OK);
    }
    match serde_json::from_slice::<Value>(&reply.body) {
        Ok(v) => {
            ctx.out.emit(&v, |v| {
                Ok(format!("{}\n", crate::output::to_json_pretty(v)))
            })?;
        }
        Err(_) => print_stdout(&String::from_utf8_lossy(&reply.body))?,
    }
    Ok(exit::OK)
}

/// One line of `quark doctor`.
struct Check {
    name: &'static str,
    status: &'static str,
    message: String,
    hint: Option<String>,
    exit: i32,
}

impl Check {
    fn ok(name: &'static str, message: impl Into<String>) -> Check {
        Check {
            name,
            status: "ok",
            message: message.into(),
            hint: None,
            exit: 0,
        }
    }
    fn warn(name: &'static str, message: impl Into<String>, hint: impl Into<String>) -> Check {
        Check {
            name,
            status: "warn",
            message: message.into(),
            hint: Some(hint.into()),
            exit: 0,
        }
    }
    fn fail(name: &'static str, e: &CliError) -> Check {
        Check {
            name,
            status: "fail",
            message: e.message.clone(),
            hint: e.hint.clone(),
            exit: e.exit,
        }
    }
}

pub fn doctor(ctx: &Ctx) -> Result<i32> {
    let mut checks = Vec::new();
    run_checks(ctx, &mut checks);
    // Last, and whatever the checks above found: it is about this command, not the server.
    checks.push(update_check());
    let ok = checks.iter().all(|c| c.status != "fail");
    let v = json!({
        "ok": ok,
        "checks": checks.iter().map(|c| json!({"name": c.name, "status": c.status, "message": c.message, "hint": c.hint})).collect::<Vec<_>>(),
    });
    let color = ctx.out.color;
    ctx.out.emit(&v, |_| {
        let mut s = String::new();
        for c in &checks {
            let mark = match c.status {
                "ok" => paint(color, Style::Green, "ok  "),
                "warn" => paint(color, Style::Yellow, "warn"),
                _ => paint(color, Style::Red, "FAIL"),
            };
            s.push_str(&format!("{mark}  {:<9} {}\n", c.name, c.message));
            if let Some(h) = &c.hint {
                s.push_str(&format!("                {h}\n"));
            }
        }
        Ok(s)
    })?;
    Ok(checks
        .iter()
        .find(|c| c.status == "fail")
        .map(|c| c.exit)
        .unwrap_or(exit::OK))
}

fn run_checks(ctx: &Ctx, checks: &mut Vec<Check>) {
    match Config::path() {
        Ok(path) if path.exists() => {
            let mut check = Check::ok(
                "config",
                format!("{} is readable by you alone.", path.display()),
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(&path)
                    && meta.permissions().mode() & 0o077 != 0
                {
                    check = Check::warn(
                        "config",
                        format!(
                            "{} can be read by other users, and it holds tokens.",
                            path.display()
                        ),
                        format!("chmod 600 {}", path.display()),
                    );
                }
            }
            if let Err(e) = Config::load_from(&path) {
                check = Check::fail("config", &e);
            }
            checks.push(check);
        }
        Ok(path) => checks.push(Check::ok(
            "config",
            format!("No configuration file yet ({}).", path.display()),
        )),
        Err(e) => checks.push(Check::fail("config", &e)),
    }

    let r = match ctx.resolved() {
        Ok(r) => r,
        Err(e) => {
            checks.push(Check::fail("server", &e));
            return;
        }
    };
    let c = match crate::client::Client::new(
        &r.server,
        r.token.clone(),
        ctx.agent().map(str::to_string),
    ) {
        Ok(c) => c,
        Err(e) => {
            checks.push(Check::fail("server", &e));
            return;
        }
    };
    match c.send_reply(Call::get("/healthz")) {
        Ok(_) => checks.push(Check::ok(
            "server",
            format!(
                "{} is up (from {}).",
                r.server,
                source_words(r.server_source, r.profile.as_deref())
            ),
        )),
        Err(e) => {
            checks.push(Check::fail("server", &e));
            return;
        }
    }
    let mut info: Option<ServerInfo> = None;
    match c.send_reply(Call::get("/info")) {
        Ok(reply) => {
            if let Ok(i) = serde_json::from_slice::<ServerInfo>(&reply.body) {
                checks.push(version_check(&i.version));
                if i.setup_required {
                    checks.push(Check::warn(
                        "setup",
                        "The server has no admin yet.",
                        "Create one with quark auth setup (the setup token is in the server's log).",
                    ));
                }
                info = Some(i);
            }
            if let Some(date) = reply.headers.get("date").and_then(|d| d.to_str().ok())
                && let Ok(at) = chrono::DateTime::parse_from_rfc2822(date)
            {
                let skew = (chrono::Utc::now() - at.with_timezone(&chrono::Utc)).num_seconds();
                if skew.abs() > 60 {
                    checks.push(Check::warn(
                        "clock",
                        format!("This machine's clock is {}s off the server's.", skew),
                        "Times shown as \"ago\" and token expiry will look wrong; sync the clock.",
                    ));
                } else {
                    checks.push(Check::ok("clock", "In step with the server."));
                }
            }
        }
        Err(e) => checks.push(Check::fail("version", &e)),
    }

    if r.token.is_none() {
        checks.push(Check::fail(
            "auth",
            &CliError::unauthenticated("No token is configured.")
                .hint("Run quark auth login, or set QUARK_TOKEN."),
        ));
    } else {
        match c
            .get("/auth/me")
            .and_then(|v| crate::output::parse::<Me>(&v))
        {
            Ok(me) => {
                checks.push(Check::ok(
                    "auth",
                    format!(
                        "Signed in as {} (token from {}).",
                        me.user.username,
                        source_words(r.token_source, r.profile.as_deref())
                    ),
                ));
                if let Some(t) = &me.token {
                    if let Some(exp) = t.expires_at {
                        let left = exp - chrono::Utc::now();
                        if left < chrono::Duration::days(7) {
                            checks.push(Check::warn(
                                "token",
                                format!("The token expires {}.", crate::output::time_and_ago(exp)),
                                "Sign in again with quark auth login before it does.",
                            ));
                        }
                    }
                    if info.as_ref().is_some_and(|i| i.features.registry)
                        && !t.scopes.contains(&quark_model::Scope::Registry)
                    {
                        checks.push(Check::warn(
                            "token",
                            "The token cannot push images (no registry scope).",
                            "quark auth login --scope read --scope write --scope registry",
                        ));
                    }
                }
                if let Some(i) = &info
                    && i.features.registry
                    && !i.registry.push_host.is_empty()
                {
                    checks.push(docker_check(&i.registry.push_host));
                }
            }
            Err(e) => checks.push(Check::fail("auth", &e)),
        }
    }

    match ctx.agent() {
        Some(agent) => {
            let mut check = Check::ok(
                "agent",
                format!("Running under {agent}; requests say so in X-Quark-Agent."),
            );
            if let Some(kind) = crate::agent::AgentKind::from_id(agent) {
                let shipped = skills::shipped();
                let records = Records::load().unwrap_or_default();
                let cwd = std::env::current_dir().unwrap_or_default();
                let missing = shipped.iter().any(|s| {
                    [SkillScope::User, SkillScope::Project].iter().all(|scope| {
                        skills::skills_dir(kind, *scope, &cwd)
                            .ok()
                            .and_then(|d| skills::state(s, &d.join(&s.dir), &records).ok())
                            .is_none_or(|st| st != State::Current)
                    })
                });
                if missing {
                    check = Check::warn(
                        "agent",
                        format!(
                            "Running under {agent}, which does not have the current Quark skills."
                        ),
                        format!("quark skills install {}", kind.id()),
                    );
                }
            }
            checks.push(check);
        }
        None => checks.push(Check::ok("agent", "No coding agent detected.")),
    }
}

/// Whether a newer release is known, from the record of the last check. It asks no one:
/// `quark update --check` does that.
fn update_check() -> Check {
    let current = env!("CARGO_PKG_VERSION");
    if let Some(latest) = update::known_newer() {
        return Check::warn(
            "update",
            format!("quark {latest} is out; this is {current}."),
            "Run quark update.",
        );
    }
    let auto = match update::auto() {
        Ok(auto) => match auto.reason {
            None => "Automatic updates are on.".to_string(),
            Some(why) => format!("Automatic updates are off: {why}."),
        },
        Err(e) => e.message,
    };
    Check::ok(
        "update",
        format!("No newer release than {current} is known. {auto}"),
    )
}

fn version_check(server: &str) -> Check {
    let client = env!("CARGO_PKG_VERSION");
    let major_minor = |v: &str| v.split('.').take(2).collect::<Vec<_>>().join(".");
    if major_minor(server) == major_minor(client) {
        Check::ok("version", format!("Server {server}, command {client}."))
    } else {
        Check::warn(
            "version",
            format!("The server runs {server} and this command is {client}."),
            "Install the command that matches the server; newer fields may be missing or refused.",
        )
    }
}

fn docker_check(push_host: &str) -> Check {
    let Some(home) = dirs::home_dir() else {
        return Check::ok(
            "docker",
            "No home directory to look for Docker's configuration in.",
        );
    };
    let dir = std::env::var_os("DOCKER_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".docker"));
    let Ok(text) = std::fs::read_to_string(dir.join("config.json")) else {
        return Check::ok(
            "docker",
            "Docker is not configured here; quark image push needs no Docker login.",
        );
    };
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let has = v["auths"]
        .as_object()
        .is_some_and(|a| a.contains_key(push_host))
        || v["credHelpers"]
            .as_object()
            .is_some_and(|a| a.contains_key(push_host));
    if has {
        Check::ok("docker", format!("Docker has a login for {push_host}."))
    } else {
        Check::warn(
            "docker",
            format!("Docker has no login for {push_host}."),
            "Run quark registry login to push and pull with docker; quark image push does not need it.",
        )
    }
}

pub fn version(ctx: &Ctx, a: VersionArgs) -> Result<i32> {
    let client = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    });
    let server = if a.client {
        None
    } else {
        match ctx.client().and_then(|c| c.get("/info")) {
            Ok(v) => Some(v),
            Err(e) => {
                ctx.out.warn(&format!(
                    "Could not ask the server for its version: {}",
                    e.message
                ));
                None
            }
        }
    };
    // A newer release the last check saw; null when none is known. Nothing is asked here.
    let newer = update::known_newer().map(|latest| json!({"latest": latest.to_string()}));
    let v = json!({"client": client, "server": server, "update": newer});
    let color = ctx.out.color;
    ctx.out.emit(&v, |v| {
        let mut d = Details::new(color);
        d.add(
            "command",
            format!(
                "{} ({}/{})",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        );
        d.opt(
            "update",
            v["update"]["latest"]
                .as_str()
                .map(|latest| format!("{latest} is out: run quark update")),
        );
        if let Some(s) = v["server"].as_object() {
            d.add(
                "server",
                s.get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown"),
            );
            d.add(
                "registry",
                if v["server"]["features"]["registry"] == true {
                    "available"
                } else {
                    "off"
                },
            );
            d.opt(
                "address",
                s.get("base_url")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            );
        }
        Ok(d.render())
    })?;
    Ok(exit::OK)
}

pub fn completion(a: CompletionArgs) -> Result<i32> {
    let mut cmd = crate::cli::command();
    let mut buf = Vec::new();
    clap_complete::generate(a.shell, &mut cmd, "quark", &mut buf);
    print_stdout(&String::from_utf8_lossy(&buf))?;
    Ok(exit::OK)
}

pub fn explain(ctx: &Ctx, a: ExplainArgs) -> Result<i32> {
    let Some(name) = a.topic else {
        let v = json!({
            "topics": topics::TOPICS.iter().map(|t| json!({"name": t.name, "aliases": t.aliases, "summary": t.summary})).collect::<Vec<_>>()
        });
        ctx.out.emit(&v, |_| Ok(topics::index()))?;
        return Ok(exit::OK);
    };
    let t = topics::find(&name).ok_or_else(|| {
        CliError::usage(format!("There is no topic \"{name}\".")).hint(format!(
            "Topics: {}.",
            topics::TOPICS
                .iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    let body = t.body.to_string();
    let v = json!({"name": t.name, "summary": t.summary, "text": body});
    // The text is the point, so people get it whole rather than a table of one row.
    match ctx.out.format {
        Format::Table | Format::Name => print_stdout(&body)?,
        _ => ctx.out.emit(&v, |_| Ok(String::new()))?,
    }
    Ok(exit::OK)
}

fn project_dir(t: &SkillsTargetArgs) -> Result<PathBuf> {
    match &t.project_dir {
        Some(d) => Ok(d.clone()),
        None => std::env::current_dir()
            .map_err(|e| CliError::local(format!("Could not tell the current directory: {e}."))),
    }
}

fn scope_name(s: SkillScope) -> &'static str {
    match s {
        SkillScope::User => "user",
        SkillScope::Project => "project",
    }
}

pub fn skills(ctx: &Ctx, cmd: SkillsSub) -> Result<i32> {
    let shipped = skills::shipped();
    match cmd {
        SkillsSub::List(t) => {
            let agents = if t.agents.is_empty() {
                crate::agent::AgentKind::ALL.to_vec()
            } else {
                skills::agents(&t.agents)?
            };
            let project = project_dir(&t)?;
            let records = Records::load()?;
            let mut installs = Vec::new();
            for agent in &agents {
                let dir = skills::skills_dir(*agent, t.scope, &project)?;
                for s in &shipped {
                    let dest = dir.join(&s.dir);
                    let st = skills::state(s, &dest, &records)?;
                    installs.push(json!({
                        "agent": agent.id(), "scope": scope_name(t.scope), "skill": s.name,
                        "path": dest.display().to_string(), "state": st,
                    }));
                }
            }
            let v = json!({
                "skills": shipped.iter().map(|s| json!({"name": s.name, "description": s.description, "files": s.files.iter().map(|f| f.0.clone()).collect::<Vec<_>>()})).collect::<Vec<_>>(),
                "installs": installs,
            });
            let color = ctx.out.color;
            ctx.out.emit(&v, |v| {
                if shipped.is_empty() {
                    return Ok("This build of quark carries no skills.\n".into());
                }
                let mut a = Table::new(color, &["SKILL", "DESCRIPTION"]);
                for s in &shipped {
                    a.row(vec![s.name.clone(), s.description.clone()]);
                }
                let mut b = Table::new(color, &["AGENT", "SCOPE", "SKILL", "STATE", "PATH"]);
                for i in v["installs"].as_array().into_iter().flatten() {
                    let state = i["state"].as_str().unwrap_or("").to_string();
                    b.row(vec![
                        i["agent"].as_str().unwrap_or("").into(),
                        i["scope"].as_str().unwrap_or("").into(),
                        i["skill"].as_str().unwrap_or("").into(),
                        state,
                        i["path"].as_str().unwrap_or("").into(),
                    ]);
                }
                Ok(format!("{}\n{}", a.render(), b.render()))
            })?;
            Ok(exit::OK)
        }
        SkillsSub::Show(a) => {
            let s = shipped
                .iter()
                .find(|s| s.name == a.name || s.dir == a.name)
                .ok_or_else(|| {
                    CliError::not_found(format!(
                        "No skill named \"{}\" ships with this command.",
                        a.name
                    ))
                    .hint("List them with quark skills list.")
                })?;
            let file = a.file.unwrap_or_else(|| "SKILL.md".into());
            let (_, bytes) = s.files.iter().find(|(p, _)| *p == file).ok_or_else(|| {
                CliError::not_found(format!("The skill {} has no file {file}.", s.name)).hint(
                    format!(
                        "Its files: {}.",
                        s.files
                            .iter()
                            .map(|f| f.0.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            })?;
            print_stdout(&String::from_utf8_lossy(bytes))?;
            Ok(exit::OK)
        }
        SkillsSub::Install(a) => install(ctx, &shipped, a, false),
        SkillsSub::Uninstall(a) => install(ctx, &shipped, a, true),
    }
}

fn install(
    ctx: &Ctx,
    shipped: &[skills::Skill],
    a: SkillsInstallArgs,
    remove: bool,
) -> Result<i32> {
    for name in &a.skills {
        if !shipped.iter().any(|s| &s.name == name || &s.dir == name) {
            return Err(CliError::usage(format!(
                "No skill named \"{name}\" ships with this command."
            ))
            .hint("List them with quark skills list."));
        }
    }
    let chosen: Vec<&skills::Skill> = shipped
        .iter()
        .filter(|s| a.skills.is_empty() || a.skills.iter().any(|n| *n == s.name || *n == s.dir))
        .collect();
    let agents = skills::agents(&a.target.agents)?;
    let project = project_dir(&a.target)?;
    let mut records = Records::load()?;
    let mut rows = Vec::new();
    let mut kept = 0;
    for agent in &agents {
        let dir = skills::skills_dir(*agent, a.target.scope, &project)?;
        for s in &chosen {
            let dest = dir.join(&s.dir);
            let key = dest.to_string_lossy().to_string();
            let st = skills::state(s, &dest, &records)?;
            let action = match (remove, st, a.force) {
                (false, State::Absent, _) => "installed",
                (false, State::Current, _) => "unchanged",
                (false, State::Outdated, _) => "updated",
                (false, State::Modified, true) => "replaced",
                (_, State::Modified, false) => "kept",
                (true, State::Absent, _) => "absent",
                (true, _, _) => "removed",
            };
            if action == "kept" {
                kept += 1;
            }
            if !a.dry_run {
                match action {
                    "installed" | "updated" | "replaced" => {
                        skills::write_skill(s, &dest)?;
                        records.installed.insert(key, s.digest());
                    }
                    "unchanged" => {
                        records.installed.insert(key, s.digest());
                    }
                    "removed" => {
                        std::fs::remove_dir_all(&dest)
                            .map_err(|e| crate::error::io_error("remove", &dest, e))?;
                        records.installed.remove(&key);
                    }
                    _ => {}
                }
            }
            rows.push(json!({
                "agent": agent.id(), "scope": scope_name(a.target.scope), "skill": s.name,
                "path": dest.display().to_string(), "action": action,
            }));
        }
    }
    if !a.dry_run {
        records.save()?;
    }
    if chosen.is_empty() {
        ctx.out
            .warn("This build of quark carries no skills, so there is nothing to do.");
    }
    if kept > 0 {
        ctx.out.warn(&format!(
            "{kept} cop{} edited after it was installed, or not installed by quark, and was kept. Pass --force to {} it.",
            if kept == 1 { "y was" } else { "ies were" },
            if remove { "remove" } else { "replace" }
        ));
    }
    let v = json!({"dry_run": a.dry_run, "items": rows});
    let color = ctx.out.color;
    ctx.out.emit(&v, |_| {
        if rows.is_empty() {
            return Ok(String::new());
        }
        let mut t = Table::new(color, &["AGENT", "SCOPE", "SKILL", "ACTION", "PATH"]);
        for r in &rows {
            t.row(vec![
                r["agent"].as_str().unwrap_or("").into(),
                r["scope"].as_str().unwrap_or("").into(),
                r["skill"].as_str().unwrap_or("").into(),
                r["action"].as_str().unwrap_or("").into(),
                r["path"].as_str().unwrap_or("").into(),
            ]);
        }
        let mut s = t.render();
        if a.dry_run {
            s.push_str("Dry run: nothing was changed.\n");
        }
        Ok(s)
    })?;
    Ok(exit::OK)
}
