//! `quark integration`, `node`, `capacity`, `usage`, `user`, `settings` and `audit`.

use quark_model::{Cu, Node, NodePatch, PolicyPatch, Settings, User, exit};
use reqwest::Method;
use serde_json::{Map, Value, json};

use super::{done, list_limit, show};
use crate::Ctx;
use crate::cli::{
    AuditArgs, AvatarSub, CloudflareSub, DomainSub, EmailCmd, EmailProvider, EmailSub,
    IntegrationSub, NodeSub, PolicySetArgs, PolicySub, SettingsSub, SmtpSecurityArg, UsageArgs,
    UsageGroupArg, UserSub,
};
use crate::client::Client;
use crate::client::{Call, idempotency_key, seg};
use crate::error::{CliError, Result, io_error};
use crate::input::{
    confirm, decode, key_value, read_document, read_secret_from, read_secret_stdin,
};
use crate::output::parse;
use crate::render;

pub fn integration(ctx: &Ctx, cmd: IntegrationSub) -> Result<i32> {
    let c = ctx.authed()?;
    let path = |id: &str| format!("/integrations/{}", seg(id));
    match cmd {
        IntegrationSub::List => show(ctx, &c.get("/integrations")?, render::integrations),
        IntegrationSub::Get(a) => show(ctx, &c.get(&path(&a.id))?, render::integration),
        IntegrationSub::Check(a) => {
            let v = c.send(
                Call::post(format!("{}/check", path(&a.id)))
                    .action(format!("check the integration {}", a.id)),
            )?;
            show(ctx, &v, render::integration)?;
            let status = v["status"].as_str().unwrap_or("");
            if status == "error" {
                let hint = if v["kind"].as_str() == Some("domain") {
                    "Check that a wildcard for the domain leads to Quark's public gateway and that the tunnel's connector is up."
                } else {
                    "Check the token's permissions (Tunnel edit for the account, DNS edit for the zone) and the zone name."
                };
                return Err(CliError::workload_failed(format!(
                    "The integration {} does not work: {}",
                    a.id,
                    v["message"].as_str().unwrap_or("no reason given")
                ))
                .hint(hint));
            }
            Ok(exit::OK)
        }
        IntegrationSub::Remove(a) => {
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!(
                    "Remove integration {}? A tunnel and DNS records Quark made for it are removed too.",
                    a.id
                ),
            )?;
            c.send(
                Call::new(Method::DELETE, path(&a.id))
                    .action(format!("remove the integration {}", a.id)),
            )?;
            done(ctx, &format!("Removed integration {}.", a.id), &a.id)
        }
        IntegrationSub::Cloudflare(cf) => {
            let CloudflareSub::Add(a) = cf.command;
            let token =
                match read_secret_from(a.token_file.as_deref(), a.token_env.as_deref(), false)? {
                    Some(t) => t,
                    None => read_secret_stdin(&ctx.out, "Cloudflare API token", false)?,
                };
            let token = token.trim().to_string();
            if token.is_empty() {
                return Err(CliError::usage("The Cloudflare API token is empty.")
                    .hint("Give it on stdin, with --token-file or with --token-env."));
            }
            let body = json!({
                "name": a.name, "account_id": a.account_id, "zone": a.zone,
                "domain": a.domain, "api_token": token,
            });
            let key = idempotency_key(a.write.idempotency_key.as_deref())?;
            let call = Call::post("/integrations/cloudflare")
                .query_opt("scope", a.platform.then_some("platform"))
                .json(body)
                .key(Some(key))
                .action(format!("connect the Cloudflare zone {}", a.zone));
            show(ctx, &c.send(call)?, render::integration)
        }
        IntegrationSub::Domain(d) => {
            let DomainSub::Add(a) = d.command;
            let token = match read_secret_from(
                a.tunnel_token_file.as_deref(),
                a.tunnel_token_env.as_deref(),
                false,
            )? {
                Some(t) => Some(t),
                None if a.tunnel_token_stdin => {
                    Some(read_secret_stdin(&ctx.out, "tunnel token", false)?)
                }
                None => None,
            };
            let mut body = json!({"name": a.name, "domain": a.domain});
            if let Some(t) = token {
                let t = t.trim();
                if t.is_empty() {
                    return Err(CliError::usage("The tunnel token is empty.").hint(
                        "Give it with --tunnel-token-file, --tunnel-token-env or --tunnel-token-stdin, or leave all three out when the tunnel's connector runs elsewhere.",
                    ));
                }
                body["tunnel_token"] = json!(t);
            }
            let key = idempotency_key(a.write.idempotency_key.as_deref())?;
            let call = Call::post("/integrations/domain")
                .query_opt("scope", a.platform.then_some("platform"))
                .json(body)
                .key(Some(key))
                .action(format!("publish under the domain {}", a.domain));
            show(ctx, &c.send(call)?, render::integration)
        }
    }
}

pub fn node(ctx: &Ctx, cmd: NodeSub) -> Result<i32> {
    let c = ctx.authed()?;
    let path = |n: &str| format!("/nodes/{}", seg(n));
    match cmd {
        NodeSub::List => show(ctx, &c.get("/nodes")?, render::nodes),
        NodeSub::Get(a) => show(ctx, &c.get(&path(&a.name))?, render::node),
        NodeSub::Set(a) => {
            let mut patch = NodePatch {
                schedulable: a.schedulable,
                pool: a.pool.clone(),
                reserve: None,
            };
            if a.reserve_cpu.is_some() || a.reserve_memory.is_some() || a.reserve_gpu.is_some() {
                // The reserve is replaced as a whole, so fill in what was not given from the node.
                let n: Node = parse(&c.get(&path(&a.name))?)?;
                let mut r = n.reserve;
                if let Some(x) = a.reserve_cpu {
                    r.cpu = x;
                }
                if let Some(x) = a.reserve_memory {
                    r.memory = x;
                }
                if let Some(x) = a.reserve_gpu {
                    r.gpu = x;
                }
                patch.reserve = Some(r);
            }
            if patch == NodePatch::default() {
                return Err(CliError::usage(
                    "Nothing to change: pass --pool, --schedulable or a --reserve-* flag.",
                ));
            }
            let body = serde_json::to_value(&patch)
                .map_err(|e| CliError::local(format!("Could not encode the change: {e}.")))?;
            show(
                ctx,
                &c.send(Call::new(Method::PATCH, path(&a.name)).json(body))?,
                render::node,
            )
        }
    }
}

pub fn capacity(ctx: &Ctx) -> Result<i32> {
    let c = ctx.authed()?;
    show(ctx, &c.get("/capacity")?, render::capacity)
}

pub fn usage(ctx: &Ctx, a: UsageArgs) -> Result<i32> {
    let c = ctx.authed()?;
    if a.users {
        return show(ctx, &c.get("/usage/users")?, render::user_usages);
    }
    if a.nodes {
        return show(ctx, &c.get("/usage/nodes")?, render::node_usages);
    }
    if let Some(group) = a.by {
        let to = a.to.unwrap_or_else(chrono::Utc::now);
        let from = a.from.unwrap_or(to - chrono::Duration::days(7));
        if from >= to {
            return Err(CliError::usage("--from must be before --to."));
        }
        let step = a.step.map(|s| s.secs()).unwrap_or(86_400);
        if step < 3600 {
            return Err(CliError::usage("--step must be at least 1h."));
        }
        let group = match group {
            UsageGroupArg::Total => "total",
            UsageGroupArg::User => "user",
            UsageGroupArg::Node => "node",
            UsageGroupArg::Kind => "kind",
            UsageGroupArg::Workload => "workload",
        };
        let call = Call::get("/usage/series")
            .query("group", group)
            .query(
                "from",
                from.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            )
            .query("to", to.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            .query("step", step)
            .query_opt("user", a.user.as_deref());
        return show(ctx, &c.send(call)?, render::usage_series);
    }
    show(
        ctx,
        &c.send(Call::get("/usage").query_opt("user", a.user.as_deref()))?,
        render::usage,
    )
}

fn upath(u: &str) -> String {
    format!("/users/{}", seg(u))
}

/// `user`, or the signed-in user when none is given.
fn whose(c: &Client, user: Option<String>) -> Result<String> {
    match user {
        Some(u) => Ok(u),
        None => {
            let me: quark_model::Me = parse(&c.get("/auth/me")?)?;
            Ok(me.user.username)
        }
    }
}

/// Reads a picture and checks it as the server will: its size first, then its kind by its first
/// bytes, so a wrong file is refused here without an upload.
fn read_picture(path: &std::path::Path) -> Result<(Vec<u8>, quark_model::AvatarKind)> {
    let max = quark_model::AVATAR_MAX_BYTES;
    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CliError::usage(format!("There is no file {}.", path.display()))
        } else {
            io_error("read", path, e)
        }
    })?;
    if meta.len() > max as u64 {
        return Err(CliError::usage(format!(
            "{} is {} KiB; a picture may be at most {} KiB.",
            path.display(),
            meta.len().div_ceil(1024),
            max / 1024
        ))
        .hint(
            "Crop or compress it first, or choose it in the dashboard, which crops it for you.",
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| io_error("read", path, e))?;
    let kind = quark_model::AvatarKind::sniff(&bytes).ok_or_else(|| {
        CliError::usage(format!(
            "{} is not a PNG, JPEG or WebP file.",
            path.display()
        ))
        .hint("Its kind is read from the file itself, not from its name.")
    })?;
    Ok((bytes, kind))
}

pub fn user(ctx: &Ctx, cmd: UserSub) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd {
        UserSub::List(l) => {
            let v = c.list(Call::get("/users"), list_limit(ctx, &l), l.cursor.clone())?;
            show(ctx, &v, render::users)
        }
        UserSub::Create(a) => {
            quark_model::ids::validate_username(&a.username)
                .map_err(|e| CliError::usage(format!("{e}.")))?;
            let password = if a.password_stdin {
                let p = read_secret_stdin(&ctx.out, "password", false)?;
                if p.chars().count() < quark_model::user::PASSWORD_MIN {
                    return Err(CliError::usage(format!(
                        "The password must be at least {} characters.",
                        quark_model::user::PASSWORD_MIN
                    )));
                }
                Some(p)
            } else {
                None
            };
            let body = json!({
                "username": a.username, "email": a.email, "display_name": a.display_name,
                "role": a.role.unwrap_or_default().as_str(), "password": password,
                "send_email": !a.no_email,
            });
            let key = idempotency_key(a.write.idempotency_key.as_deref())?;
            let v = c.send(
                Call::post("/users")
                    .json(body)
                    .key(Some(key))
                    .action(format!("create the user {}", a.username)),
            )?;
            show(ctx, &v, render::created_user)
        }
        UserSub::Get(a) => show(ctx, &c.get(&upath(&a.username))?, render::user),
        UserSub::Update(a) => {
            let mut body = Map::new();
            if let Some(e) = a.email {
                body.insert("email".into(), json!(e));
            }
            if let Some(d) = a.display_name {
                body.insert("display_name".into(), json!(d));
            }
            if let Some(r) = a.role {
                body.insert("role".into(), json!(r.as_str()));
            }
            if body.is_empty() {
                return Err(CliError::usage(
                    "Nothing to change: pass --email, --display-name or --role.",
                ));
            }
            show(
                ctx,
                &c.send(Call::new(Method::PATCH, upath(&a.username)).json(Value::Object(body)))?,
                render::user,
            )
        }
        UserSub::Disable(a) => {
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!(
                    "Disable {}? They are signed out everywhere and their work stops.",
                    a.username
                ),
            )?;
            show(
                ctx,
                &c.send(
                    Call::new(Method::PATCH, upath(&a.username))
                        .json(json!({"status": "disabled"})),
                )?,
                render::user,
            )
        }
        UserSub::Enable(a) => show(
            ctx,
            &c.send(
                Call::new(Method::PATCH, upath(&a.username)).json(json!({"status": "active"})),
            )?,
            render::user,
        ),
        UserSub::Delete(a) => {
            let q = if a.force {
                format!(
                    "Delete {} and cancel and remove all their unfinished work?",
                    a.username
                )
            } else {
                format!("Delete {}?", a.username)
            };
            confirm(&ctx.out, a.yes.yes, &q)?;
            c.send(
                Call::new(Method::DELETE, upath(&a.username))
                    .flag("force", a.force)
                    .action(format!("delete the user {}", a.username)),
            )?;
            done(ctx, &format!("Deleted user {}.", a.username), &a.username)
        }
        UserSub::Invite(a) => {
            let v = c.send(
                Call::post(format!("{}/invite", upath(&a.username)))
                    .query_opt("send_email", a.no_email.then_some("false"))
                    .action(format!("invite {}", a.username)),
            )?;
            show(ctx, &v, render::invite)
        }
        UserSub::Directory => show(ctx, &c.get("/directory")?, render::directory),
        UserSub::Avatar(a) => match a.command {
            AvatarSub::Set(a) => {
                let (bytes, kind) = read_picture(&a.file)?;
                let who = whose(&c, a.user)?;
                let v = c.send(
                    Call::new(Method::PUT, format!("{}/avatar", upath(&who)))
                        .raw(bytes, kind.content_type())
                        .action(format!("set the picture of {who}")),
                )?;
                show(ctx, &v, render::user)
            }
            AvatarSub::Remove(a) => {
                let who = whose(&c, a.user)?;
                confirm(&ctx.out, a.yes.yes, &format!("Remove {who}'s picture?"))?;
                c.send(
                    Call::new(Method::DELETE, format!("{}/avatar", upath(&who)))
                        .action(format!("remove the picture of {who}")),
                )?;
                done(ctx, &format!("Removed {who}'s picture."), &who)
            }
        },
        UserSub::Policy(p) => match p.command {
            PolicySub::Get(a) => show(ctx, &c.get(&upath(&a.username))?, render::user),
            PolicySub::Set(a) => {
                let u: User = parse(&c.get(&upath(&a.username))?)?;
                let patch = apply_policy(
                    if a.reset {
                        PolicyPatch::default()
                    } else {
                        u.overrides.clone()
                    },
                    &a,
                )?;
                let body = json!({ "overrides": patch });
                if a.dry_run {
                    // The effective policy is the role's default with the overrides applied, and
                    // the role defaults live in the platform settings.
                    let settings: Settings = parse(&c.get("/settings")?)?;
                    let after = settings.roles.for_role(u.role).with(&patch);
                    let v = json!({"username": u.username, "overrides": patch, "policy": after});
                    let color = ctx.out.color;
                    ctx.out
                        .emit(&v, |_| Ok(render::policy_table(color, &after, &patch)))?;
                    return Ok(exit::OK);
                }
                show(
                    ctx,
                    &c.send(Call::new(Method::PATCH, upath(&a.username)).json(body))?,
                    render::user,
                )
            }
        },
    }
}

const PERMISSIONS: &[&str] = &[
    "submit_jobs",
    "preempt",
    "native_runtime",
    "create_services",
    "persistent_services",
    "public_services",
    "push_images",
    "manage_dashboards",
    "own_integrations",
];

const NULLABLE: &[&str] = &["cu_weekly", "cu_monthly", "registry_quota", "pools"];

/// Applies `policy set` flags to a user's overrides, working on JSON so each field is named
/// the way the API names it.
pub fn apply_policy(base: PolicyPatch, a: &PolicySetArgs) -> Result<PolicyPatch> {
    let mut m = match serde_json::to_value(&base) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let norm = |s: &str| s.trim().replace('-', "_");
    let all_fields: Vec<String> =
        match serde_json::to_value(quark_model::Policy::default_for(quark_model::Role::Member)) {
            Ok(Value::Object(p)) => p.keys().cloned().collect(),
            _ => Vec::new(),
        };
    for f in &a.inherit {
        let f = norm(f);
        if !all_fields.contains(&f) {
            return Err(CliError::usage(format!(
                "--inherit: \"{f}\" is not a policy field; see quark explain policy."
            )));
        }
        m.remove(&f);
    }
    for (list, on) in [(&a.allow, true), (&a.deny, false)] {
        for p in list.iter() {
            let p = norm(p);
            if !PERMISSIONS.contains(&p.as_str()) {
                return Err(CliError::usage(format!(
                    "\"{p}\" is not a permission; use {}.",
                    PERMISSIONS
                        .iter()
                        .map(|s| s.replace('_', "-"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            m.insert(p, json!(on));
        }
    }
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            m.insert(k.to_string(), v);
        }
    };
    put("max_priority", a.max_priority.map(|p| json!(p.as_str())));
    put("max_cpu", a.max_cpu.map(|v| json!(v.to_string())));
    put("max_memory", a.max_memory.map(|v| json!(v.to_string())));
    put("max_gpu", a.max_gpu.map(|v| json!(v)));
    put("max_workers", a.max_workers.map(|v| json!(v)));
    put("max_replicas", a.max_replicas.map(|v| json!(v)));
    put("max_runtime", a.max_runtime.map(|v| json!(v.secs())));
    put(
        "max_temporary_ttl",
        a.max_temporary_ttl.map(|v| json!(v.secs())),
    );
    put("max_running_jobs", a.max_running_jobs.map(|v| json!(v)));
    put("max_queued_jobs", a.max_queued_jobs.map(|v| json!(v)));
    put("max_services", a.max_services.map(|v| json!(v)));
    put("pools", a.pools.as_ref().map(|v| json!(v)));
    for (k, v) in [("cu_weekly", a.cu_weekly), ("cu_monthly", a.cu_monthly)] {
        if let Some(x) = v {
            if !x.is_finite() || x < 0.0 {
                return Err(CliError::usage(format!(
                    "--{} must be a non-negative number.",
                    k.replace('_', "-")
                )));
            }
            put(k, Some(json!(Cu(x))));
        }
    }
    put(
        "registry_quota",
        a.registry_quota.map(|v| json!(v.to_string())),
    );
    for f in &a.unlimited {
        let f = norm(f);
        if !NULLABLE.contains(&f.as_str()) {
            return Err(CliError::usage(format!(
                "--unlimited: \"{f}\" cannot be unlimited; use cu-weekly, cu-monthly, registry-quota or pools."
            )));
        }
        m.insert(f, Value::Null);
    }
    decode(Value::Object(m), "The policy overrides")
}

pub fn settings(ctx: &Ctx, cmd: SettingsSub) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd {
        SettingsSub::Get => show(ctx, &c.get("/settings")?, render::yaml),
        SettingsSub::Email(e) => email(ctx, e),
        SettingsSub::Set(a) => {
            let next: Value = match &a.file {
                Some(f) => read_document(f)?,
                None => {
                    let mut v = c.get("/settings")?;
                    for pair in &a.pairs {
                        let (k, raw) = key_value(pair, "settings set")?;
                        let value: Value =
                            crate::input::parse_document(&raw, &format!("The value of {k}"))
                                .unwrap_or(Value::String(raw.clone()));
                        set_path(&mut v, &k, value)?;
                    }
                    v
                }
            };
            let s: Settings = decode(next, "The settings")?;
            s.validate().map_err(CliError::usage)?;
            let body = serde_json::to_value(&s)
                .map_err(|e| CliError::local(format!("Could not encode the settings: {e}.")))?;
            if a.dry_run {
                return show(ctx, &body, render::yaml);
            }
            show(
                ctx,
                &c.send(Call::new(Method::PUT, "/settings").json(body))?,
                render::yaml,
            )
        }
        SettingsSub::Edit(_) => {
            if !ctx.out.interactive() {
                return Err(
                    CliError::usage("settings edit needs a person at a terminal.").hint(
                        "Use quark settings set KEY=VALUE, or quark settings set -f settings.yaml.",
                    ),
                );
            }
            let current = c.get("/settings")?;
            let text = crate::output::to_yaml(&current);
            let mut file = tempfile::Builder::new()
                .prefix("quark-settings-")
                .suffix(".yaml")
                .tempfile()
                .map_err(|e| CliError::local(format!("Could not create a temporary file: {e}.")))?;
            use std::io::Write;
            file.write_all(text.as_bytes()).map_err(|e| {
                CliError::local(format!("Could not write the temporary file: {e}."))
            })?;
            let editor = std::env::var("VISUAL")
                .or_else(|_| std::env::var("EDITOR"))
                .unwrap_or_else(|_| "vi".into());
            let mut parts = editor.split_whitespace();
            let program = parts.next().unwrap_or("vi");
            let status = std::process::Command::new(program)
                .args(parts)
                .arg(file.path())
                .status()
                .map_err(|e| {
                    CliError::local(format!("Could not start the editor {editor}: {e}."))
                        .hint("Set VISUAL or EDITOR.")
                })?;
            if !status.success() {
                return Err(CliError::client(
                    "aborted",
                    exit::FAILED,
                    "The editor failed; nothing was saved.",
                ));
            }
            let edited = std::fs::read_to_string(file.path())
                .map_err(|e| CliError::local(format!("Could not read the edited file: {e}.")))?;
            if edited == text {
                ctx.out.note("No changes.");
                return Ok(exit::OK);
            }
            let s: Settings = decode(
                crate::input::parse_document(&edited, "The edited settings")?,
                "The edited settings",
            )?;
            s.validate().map_err(CliError::usage)?;
            let body = serde_json::to_value(&s)
                .map_err(|e| CliError::local(format!("Could not encode the settings: {e}.")))?;
            show(
                ctx,
                &c.send(Call::new(Method::PUT, "/settings").json(body))?,
                render::yaml,
            )
        }
    }
}

fn email(ctx: &Ctx, cmd: EmailCmd) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd.command.unwrap_or(EmailSub::Get) {
        EmailSub::Get => show(ctx, &c.get("/settings/mail")?, render::mail_settings),
        EmailSub::Set(set) => {
            let body = match set.provider {
                EmailProvider::Ses(a) => {
                    let secret = read_email_secret(
                        ctx,
                        a.secret.secret_file.as_deref(),
                        a.secret.secret_env.as_deref(),
                        a.secret.secret_stdin,
                        "secret access key",
                    )?;
                    let mut b = json!({
                        "provider": "ses", "from": a.from, "region": a.region,
                        "access_key_id": a.access_key_id, "port": a.port,
                    });
                    if let Some(s) = secret {
                        b["secret_access_key"] = json!(s);
                    }
                    b
                }
                EmailProvider::Smtp(a) => {
                    let password = read_email_secret(
                        ctx,
                        a.password_file.as_deref(),
                        a.password_env.as_deref(),
                        a.password_stdin,
                        "SMTP password",
                    )?;
                    let (security, port) = match a.security {
                        SmtpSecurityArg::Tls => ("tls", 465),
                        SmtpSecurityArg::Starttls => ("starttls", 587),
                        SmtpSecurityArg::None => ("none", 25),
                    };
                    let mut b = json!({
                        "provider": "smtp", "from": a.from, "host": a.host,
                        "port": a.port.unwrap_or(port), "security": security,
                        "username": a.username,
                    });
                    if let Some(p) = password {
                        b["password"] = json!(p);
                    }
                    b
                }
            };
            show(
                ctx,
                &c.send(
                    Call::new(Method::PUT, "/settings/mail")
                        .json(body)
                        .action("save the email settings"),
                )?,
                render::mail_settings,
            )
        }
        EmailSub::Test => show(
            ctx,
            &c.send(
                Call::post("/settings/mail/test")
                    .action("send a test email")
                    .once(),
            )?,
            render::mail_test,
        ),
        EmailSub::Off(y) => {
            confirm(
                &ctx.out,
                y.yes,
                "Stop sending email? Invite and reset links are then shown to copy by hand.",
            )?;
            c.send(Call::new(Method::DELETE, "/settings/mail").action("turn email off"))?;
            done(ctx, "Email is off.", "off")
        }
    }
}

/// A secret for the email settings, from a file, a variable or stdin; `None` keeps the saved one.
fn read_email_secret(
    ctx: &Ctx,
    file: Option<&std::path::Path>,
    env: Option<&str>,
    stdin: bool,
    what: &str,
) -> Result<Option<String>> {
    let s = match read_secret_from(file, env, false)? {
        Some(s) => s,
        None if stdin => read_secret_stdin(&ctx.out, what, false)?,
        None => return Ok(None),
    };
    let s = s.trim().to_string();
    if s.is_empty() {
        return Err(CliError::usage(format!("The {what} is empty.")));
    }
    Ok(Some(s))
}

/// Sets `a.b.c` in a JSON document. Every key on the way must already exist, so a typo is an
/// error rather than a new field the server then refuses.
pub fn set_path(doc: &mut Value, path: &str, value: Value) -> Result<()> {
    let keys: Vec<&str> = path.split('.').collect();
    let mut cur = doc;
    for (i, k) in keys.iter().enumerate() {
        let Value::Object(m) = cur else {
            return Err(CliError::usage(format!(
                "\"{}\" is not a group of settings.",
                keys[..i].join(".")
            )));
        };
        if !m.contains_key(*k) {
            let known: Vec<&String> = m.keys().collect();
            return Err(CliError::usage(format!(
                "There is no setting \"{}\". Known here: {}.",
                keys[..=i].join("."),
                known
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        if i + 1 == keys.len() {
            m.insert((*k).to_string(), value);
            return Ok(());
        }
        cur = m.get_mut(*k).expect("checked above");
    }
    Ok(())
}

pub fn audit(ctx: &Ctx, a: AuditArgs) -> Result<i32> {
    let c = ctx.authed()?;
    let call = Call::get("/audit")
        .query_opt("actor", a.actor.as_deref())
        .query_opt("action", a.action.as_deref())
        .query_opt("target", a.target.as_deref())
        .query_opt(
            "since",
            a.since
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        )
        .query_opt(
            "until",
            a.until
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        );
    let v = c.list(call, list_limit(ctx, &a.list), a.list.cursor.clone())?;
    show(ctx, &v, render::audit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_must_exist() {
        let mut v = json!({"queue": {"backfill": true}, "cu": {"gpu": 10.0}});
        set_path(&mut v, "queue.backfill", json!(false)).unwrap();
        assert_eq!(v["queue"]["backfill"], false);
        assert!(set_path(&mut v, "queue.backfil", json!(false)).is_err());
        assert!(set_path(&mut v, "queue.backfill.x", json!(1)).is_err());
    }

    #[test]
    fn policy_flags() {
        let a = PolicySetArgs {
            username: "grace".into(),
            allow: vec!["native-runtime".into()],
            max_priority: Some(quark_model::Priority::Urgent),
            cu_weekly: Some(1000.0),
            unlimited: vec!["cu-monthly".into()],
            ..Default::default()
        };
        let p = apply_policy(PolicyPatch::default(), &a).unwrap();
        assert_eq!(p.native_runtime, Some(true));
        assert_eq!(p.max_priority, Some(quark_model::Priority::Urgent));
        assert_eq!(p.cu_weekly, Some(Some(Cu(1000.0))));
        assert_eq!(p.cu_monthly, Some(None));
        let v = serde_json::to_value(&p).unwrap();
        assert!(v["cu_monthly"].is_null() && v.get("cu_monthly").is_some());

        let inherit = PolicySetArgs {
            inherit: vec!["max-priority".into()],
            ..Default::default()
        };
        assert_eq!(
            apply_policy(p.clone(), &inherit).unwrap().max_priority,
            None
        );
        assert!(
            apply_policy(
                p.clone(),
                &PolicySetArgs {
                    allow: vec!["fly".into()],
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert!(
            apply_policy(
                p,
                &PolicySetArgs {
                    unlimited: vec!["max-cpu".into()],
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
}
