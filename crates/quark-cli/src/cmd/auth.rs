//! `quark auth`, `whoami`, `token` and `context`.

use std::time::{Duration, Instant};

use quark_model::{CreatedToken, DeviceCode, DeviceGrant, ErrorCode, Me, Scope, exit};
use reqwest::Method;
use serde_json::{Value, json};

use super::{done, list_limit, show};
use crate::Ctx;
use crate::cli::{AuthSub, ContextSub, LoginArgs, SetupArgs, TokenSub};
use crate::client::{Call, Client, Reply, idempotency_key, seg};
use crate::config::{Config, ContextEntry, normalise_server};
use crate::error::{CliError, Result};
use crate::input::{confirm, read_secret_from, read_secret_stdin};
use crate::output::{Details, Format, Table, parse, print_stdout};
use crate::render;

/// The scopes a token from `auth login` gets unless `--scope` says otherwise: enough to run
/// work and push images, without admin.
const DEFAULT_SCOPES: [Scope; 3] = [Scope::Read, Scope::Write, Scope::Registry];

pub fn run(ctx: &Ctx, cmd: AuthSub) -> Result<i32> {
    match cmd {
        AuthSub::Login(a) => login(ctx, a),
        AuthSub::Logout(_) => logout(ctx),
        AuthSub::Status(_) => status(ctx),
        AuthSub::Token(_) => {
            let r = ctx.resolved()?;
            match r.token {
                Some(t) => {
                    print_stdout(&format!("{t}\n"))?;
                    Ok(exit::OK)
                }
                None => Err(CliError::unauthenticated(format!(
                    "You are not signed in to {}.",
                    r.server
                ))
                .hint("Run quark auth login.")),
            }
        }
        AuthSub::Setup(a) => setup(ctx, a),
    }
}

/// The server and context name a sign-in is for.
fn target(ctx: &Ctx, server: Option<&str>, name: Option<&str>) -> Result<(Config, String, String)> {
    let config = ctx.config()?;
    let name = name
        .map(str::to_string)
        .or_else(|| config.selected(ctx.global.context.as_deref()))
        .unwrap_or_else(|| "default".to_string());
    quark_model::ids::validate_name("context", &name)
        .map_err(|e| CliError::usage(format!("{e}.")))?;
    let server = match server {
        Some(s) => normalise_server(s)?,
        None => match config.contexts.get(&name) {
            Some(e) => e.server.clone(),
            None => match std::env::var("QUARK_SERVER")
                .ok()
                .filter(|s| !s.trim().is_empty())
            {
                Some(s) => normalise_server(&s)?,
                None => {
                    return Err(CliError::usage("Which server? Pass --server.")
                        .hint("For example: quark auth login --server https://quark.example.com"));
                }
            },
        },
    };
    Ok((config, name, server))
}

fn client_name(explicit: Option<String>) -> String {
    explicit.unwrap_or_else(|| {
        let host = hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "this machine".into());
        format!("quark on {host}")
    })
}

fn scopes(given: Vec<Scope>) -> Vec<Scope> {
    if given.is_empty() {
        DEFAULT_SCOPES.to_vec()
    } else {
        given
    }
}

fn login(ctx: &Ctx, a: LoginArgs) -> Result<i32> {
    let (config, name, server) = target(ctx, a.server.as_deref(), a.context_name.as_deref())?;
    let anon = Client::new(&server, None, ctx.agent().map(str::to_string))?;
    let (token, token_id) = if a.token_stdin {
        let t = read_secret_stdin(&ctx.out, "API token", false)?
            .trim()
            .to_string();
        if t.is_empty() {
            return Err(CliError::usage("The token on stdin is empty."));
        }
        (t, None)
    } else if let Some(username) = &a.username {
        let password = read_secret_stdin(&ctx.out, "password", false)?;
        let reply = anon.send_reply(
            Call::post("/auth/login")
                .json(json!({"login": username, "password": password}))
                .action("sign in"),
        )?;
        let created = mint_named(
            &anon,
            &reply,
            a.client_name.clone(),
            scopes(a.scopes.clone()),
        )?;
        (created.secret, Some(created.token.id))
    } else {
        device_flow(ctx, &anon, &a)?
    };
    finish_login(ctx, config, name, server, token, token_id, !a.no_use)
}

/// Checks a new token against the server, saves it in the context and prints who it belongs to.
fn finish_login(
    ctx: &Ctx,
    mut config: Config,
    name: String,
    server: String,
    token: String,
    token_id: Option<String>,
    make_current: bool,
) -> Result<i32> {
    let c = Client::new(
        &server,
        Some(token.clone()),
        ctx.agent().map(str::to_string),
    )?;
    let v = c.get("/auth/me").map_err(|e| {
        if e.code == ErrorCode::Unauthenticated.as_str() {
            CliError::unauthenticated(format!("{server} does not accept this token."))
                .hint("Check that it was copied whole and has not expired or been revoked.")
        } else {
            e
        }
    })?;
    let me: Me = parse(&v)?;
    let entry = ContextEntry {
        server: server.clone(),
        token: Some(token),
        username: Some(me.user.username.clone()),
        token_id: token_id.or_else(|| me.token.as_ref().map(|t| t.id.clone())),
    };
    config.contexts.insert(name.clone(), entry);
    if make_current || config.current.is_none() {
        config.current = Some(name.clone());
    }
    config.save()?;
    ctx.out.note(&format!(
        "Signed in to {server} as {} (context {name}).",
        me.user.username
    ));
    show(ctx, &v, render::me)
}

/// Creates the token a password sign-in ends with. Signing in again from the same machine must
/// not trip over the token the last sign-in left there: the default name gets a number when it
/// is taken, as the server does for a sign-in approved in a browser. A name the person chose
/// with `--client-name` is theirs to change, so that conflict is reported.
fn mint_named(
    c: &Client,
    session: &Reply,
    explicit: Option<String>,
    scopes: Vec<Scope>,
) -> Result<CreatedToken> {
    let base = client_name(explicit.clone());
    let mut n = 1;
    loop {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        match mint_token(c, session, name, scopes.clone()) {
            Err(e) if explicit.is_none() && n < 50 && e.code == ErrorCode::Conflict.as_str() => {
                n += 1;
            }
            other => return other,
        }
    }
}

/// Turns a browser session into an API token: the session cookie authenticates `POST /tokens`
/// and the CSRF cookie's value goes in `X-Quark-CSRF`. Over HTTPS the server names both with the
/// `__Host-` prefix.
fn mint_token(
    c: &Client,
    session: &Reply,
    name: String,
    scopes: Vec<Scope>,
) -> Result<CreatedToken> {
    let mut cookies = Vec::new();
    let mut csrf = None;
    for v in session.headers.get_all("set-cookie") {
        let Ok(s) = v.to_str() else { continue };
        let pair = s.split(';').next().unwrap_or("").trim();
        if let Some((k, val)) = pair.split_once('=') {
            if k == "quark_csrf" || k == "__Host-quark_csrf" {
                csrf = Some(val.to_string());
            }
            cookies.push(pair.to_string());
        }
    }
    if cookies.is_empty() {
        return Err(CliError::local(
            "The server signed you in but set no session cookie, so no token could be made.",
        )
        .hint("Create a token in the dashboard and use quark auth login --token-stdin."));
    }
    let mut call = Call::post("/tokens")
        .json(json!({"name": name, "scopes": scopes}))
        .key(Some(crate::client::new_idempotency_key()))
        .header("Cookie", cookies.join("; "))
        .action("create an API token");
    if let Some(csrf) = csrf {
        call = call.header("X-Quark-CSRF", csrf);
    }
    parse(&c.send(call)?)
}

fn device_flow(ctx: &Ctx, c: &Client, a: &LoginArgs) -> Result<(String, Option<String>)> {
    let start = json!({"client_name": client_name(a.client_name.clone()), "scopes": scopes(a.scopes.clone())});
    let code: DeviceCode = parse(
        &c.send(
            Call::post("/auth/device")
                .json(start)
                .action("start signing in"),
        )?,
    )?;
    if ctx.out.json_errors() && !ctx.out.stderr_tty {
        // A program reads stderr too: give it the URL as data so it can hand it to a person.
        eprintln!(
            "{}",
            json!({"device": {"user_code": code.user_code, "verification_url": code.verification_url, "expires_in": code.expires_in}})
        );
    } else {
        eprintln!(
            "To sign in, open {} and confirm the code {}.",
            code.verification_url, code.user_code
        );
    }
    if ctx.out.interactive()
        && !a.no_browser
        && open::that_detached(&code.verification_url).is_err()
    {
        ctx.out
            .note("Could not open a browser; open the address yourself.");
    }
    ctx.out.note("Waiting for the code to be confirmed...");
    let deadline = Instant::now() + Duration::from_secs(code.expires_in.max(1));
    let mut interval = Duration::from_secs(code.interval.clamp(1, 60));
    loop {
        if Instant::now() >= deadline {
            return Err(expired());
        }
        std::thread::sleep(interval);
        let poll =
            c.send(Call::post("/auth/device/token").json(json!({"device_code": code.device_code})));
        let v = match poll {
            Ok(v) => v,
            Err(e) if e.code == ErrorCode::RateLimited.as_str() => {
                // Polling too fast: slow down for the rest of the flow.
                interval += Duration::from_secs(5);
                continue;
            }
            Err(e) if e.retryable || e.code == ErrorCode::Unavailable.as_str() => continue,
            Err(e) => return Err(e),
        };
        match parse::<DeviceGrant>(&v)? {
            DeviceGrant::Pending => continue,
            DeviceGrant::Approved { token, .. } => return Ok((token.secret, Some(token.token.id))),
            DeviceGrant::Denied => {
                return Err(CliError::api(
                    ErrorCode::Forbidden,
                    "The sign-in was denied in the browser.",
                )
                .hint("Run quark auth login again if that was a mistake."));
            }
            DeviceGrant::Expired => return Err(expired()),
        }
    }
}

fn expired() -> CliError {
    CliError::unauthenticated("The sign-in code expired before it was confirmed.")
        .hint("Run quark auth login again.")
}

fn setup(ctx: &Ctx, a: SetupArgs) -> Result<i32> {
    let (config, name, server) = target(ctx, a.server.as_deref(), a.context_name.as_deref())?;
    let setup_token = read_secret_from(
        a.setup_token_file.as_deref(),
        a.setup_token_env.as_deref(),
        false,
    )?
    .ok_or_else(|| {
        CliError::usage("Give the setup token with --setup-token-file or --setup-token-env.")
    })?
    .trim()
    .to_string();
    let password = match read_secret_from(a.password_file.as_deref(), None, false)? {
        Some(p) => p,
        None if a.password_stdin => read_secret_stdin(&ctx.out, "password", false)?,
        None => {
            return Err(CliError::usage(
                "Give the admin's password with --password-stdin or --password-file.",
            ));
        }
    };
    if password.chars().count() < quark_model::user::PASSWORD_MIN {
        return Err(CliError::usage(format!(
            "The password must be at least {} characters.",
            quark_model::user::PASSWORD_MIN
        )));
    }
    quark_model::ids::validate_username(&a.username)
        .map_err(|e| CliError::usage(format!("{e}.")))?;
    let anon = Client::new(&server, None, ctx.agent().map(str::to_string))?;
    let body = json!({
        "setup_token": setup_token, "username": a.username, "email": a.email,
        "display_name": a.display_name, "password": password,
    });
    let reply = anon.send_reply(
        Call::post("/auth/setup")
            .json(body)
            .action("create the first admin"),
    )?;
    let mut all = DEFAULT_SCOPES.to_vec();
    all.push(Scope::Admin);
    let created = mint_token(&anon, &reply, client_name(None), all)?;
    finish_login(
        ctx,
        config,
        name,
        server,
        created.secret,
        Some(created.token.id),
        true,
    )
}

fn logout(ctx: &Ctx) -> Result<i32> {
    let r = ctx.resolved()?;
    if r.token_source != "context" {
        return Err(CliError::usage(format!(
            "The token comes from {}, not from a saved context, so there is nothing to sign out of here.",
            r.token_source
        ))
        .hint("Unset QUARK_TOKEN or QUARK_TOKEN_FILE; revoke the token with quark token delete if it should stop working."));
    }
    let Some(name) = r.context.clone() else {
        return Err(CliError::usage("No context is selected."));
    };
    let c = Client::new(&r.server, r.token.clone(), ctx.agent().map(str::to_string))?;
    let id = match r.token_id.clone() {
        Some(id) => Some(id),
        None => c
            .get("/auth/me")
            .ok()
            .and_then(|v| parse::<Me>(&v).ok())
            .and_then(|m| m.token)
            .map(|t| t.id),
    };
    let revoked = match &id {
        Some(id) => match c.send(
            Call::new(Method::DELETE, format!("/tokens/{}", seg(id))).action("revoke the token"),
        ) {
            Ok(_) => true,
            Err(e)
                if e.code == ErrorCode::NotFound.as_str()
                    || e.code == ErrorCode::Unauthenticated.as_str() =>
            {
                true
            }
            Err(e) => {
                ctx.out.warn(&format!(
                    "The token was not revoked on the server: {}",
                    e.message
                ));
                false
            }
        },
        None => {
            ctx.out
                .warn("The token's id is unknown, so it was not revoked on the server.");
            false
        }
    };
    let mut config = ctx.config()?;
    if let Some(e) = config.contexts.get_mut(&name) {
        e.token = None;
        e.token_id = None;
        e.username = None;
    }
    config.save()?;
    let v = json!({"context": name, "server": r.server, "revoked": revoked});
    ctx.out.emit(&v, |_| {
        Ok(format!("Signed out of {} (context {name}).\n", r.server))
    })?;
    Ok(exit::OK)
}

fn status(ctx: &Ctx) -> Result<i32> {
    let r = ctx.resolved()?;
    if r.token.is_none() {
        return Err(
            CliError::unauthenticated(format!("You are not signed in to {}.", r.server))
                .hint("Run quark auth login."),
        );
    }
    let c = Client::new(&r.server, r.token.clone(), ctx.agent().map(str::to_string))?;
    let me = c.get("/auth/me")?;
    let v = json!({
        "context": r.context, "server": r.server, "server_source": r.server_source,
        "token_source": r.token_source, "agent": ctx.agent(), "me": me,
    });
    let color = ctx.out.color;
    ctx.out.emit(&v, |v| {
        let me: Me = parse(&v["me"])?;
        let mut d = Details::new(color);
        d.add("server", format!("{} (from {})", r.server, r.server_source));
        d.opt("context", r.context.clone());
        d.add(
            "user",
            format!("{} ({})", me.user.username, me.user.role.as_str()),
        );
        d.add("token", format!("from {}", r.token_source));
        if let Some(t) = &me.token {
            d.add("token name", &t.name);
            d.add(
                "scopes",
                t.scopes
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            d.add(
                "expires",
                t.expires_at
                    .map(crate::output::time_and_ago)
                    .unwrap_or_else(|| "never".into()),
            );
        }
        d.opt("agent", ctx.agent().map(str::to_string));
        Ok(d.render())
    })?;
    Ok(exit::OK)
}

pub fn whoami(ctx: &Ctx) -> Result<i32> {
    let c = ctx.authed()?;
    show(ctx, &c.get("/auth/me")?, render::me)
}

pub fn token(ctx: &Ctx, cmd: TokenSub) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd {
        TokenSub::List(l) => {
            let v = c.list(Call::get("/tokens"), list_limit(ctx, &l), l.cursor.clone())?;
            show(ctx, &v, render::tokens)
        }
        TokenSub::Create(a) => {
            let key = idempotency_key(a.write.idempotency_key.as_deref())?;
            let body = json!({"name": a.name, "scopes": a.scopes, "expires_in": a.expires_in});
            let v = c.send(
                Call::post("/tokens")
                    .json(body)
                    .key(Some(key))
                    .action(format!("create the token {}", a.name)),
            )?;
            let created: CreatedToken = parse(&v)?;
            ctx.out.emit(&v, |_| {
                Ok(format!(
                    "Created token {} ({}). Its secret is shown once:\n{}\n",
                    created.token.name, created.token.id, created.secret
                ))
            })?;
            Ok(exit::OK)
        }
        TokenSub::Delete(a) => {
            confirm(&ctx.out, a.yes.yes, &format!("Revoke token {}?", a.id))?;
            c.send(
                Call::new(Method::DELETE, format!("/tokens/{}", seg(&a.id)))
                    .action(format!("revoke the token {}", a.id)),
            )?;
            done(ctx, &format!("Revoked token {}.", a.id), &a.id)
        }
    }
}

pub fn context(ctx: &Ctx, cmd: ContextSub) -> Result<i32> {
    let mut config = ctx.config()?;
    match cmd {
        ContextSub::List => {
            let items: Vec<Value> = config
                .contexts
                .iter()
                .map(|(name, e)| {
                    json!({
                        "name": name, "server": e.server, "username": e.username,
                        "signed_in": e.token.is_some(), "current": config.current.as_deref() == Some(name),
                    })
                })
                .collect();
            let v = json!({"current": config.current, "items": items});
            let color = ctx.out.color;
            ctx.out.emit(&v, |v| {
                let empty = Vec::new();
                let items = v["items"].as_array().unwrap_or(&empty);
                if items.is_empty() {
                    return Ok(
                        "No contexts. Add one with quark auth login --server <url>.\n".into(),
                    );
                }
                let mut t = Table::new(color, &["", "NAME", "SERVER", "USER"]);
                for i in items {
                    let user = match (i["username"].as_str(), i["signed_in"].as_bool()) {
                        (Some(u), Some(true)) => u.to_string(),
                        _ => "(signed out)".into(),
                    };
                    t.row(vec![
                        if i["current"] == true {
                            "*".into()
                        } else {
                            String::new()
                        },
                        i["name"].as_str().unwrap_or("").into(),
                        i["server"].as_str().unwrap_or("").into(),
                        user,
                    ]);
                }
                Ok(t.render())
            })?;
            Ok(exit::OK)
        }
        ContextSub::Use(a) => {
            if !config.contexts.contains_key(&a.name) {
                return Err(CliError::not_found(format!(
                    "There is no context named \"{}\".",
                    a.name
                ))
                .hint("List them with quark context list."));
            }
            config.current = Some(a.name.clone());
            config.save()?;
            context_done(ctx, &format!("Now using context {}.", a.name), &a.name)
        }
        ContextSub::Add(a) => {
            quark_model::ids::validate_name("context", &a.name)
                .map_err(|e| CliError::usage(format!("{e}.")))?;
            let server = normalise_server(&a.server)?;
            if a.token_stdin {
                let t = read_secret_stdin(&ctx.out, "API token", false)?
                    .trim()
                    .to_string();
                if t.is_empty() {
                    return Err(CliError::usage("The token on stdin is empty."));
                }
                return finish_login(ctx, config, a.name, server, t, None, a.use_it);
            }
            let entry = config.contexts.entry(a.name.clone()).or_default();
            if entry.server != server {
                // A token belongs to the server that issued it; never keep it for another.
                *entry = ContextEntry {
                    server,
                    ..Default::default()
                };
            }
            if a.use_it || config.current.is_none() {
                config.current = Some(a.name.clone());
            }
            config.save()?;
            context_done(
                ctx,
                &format!(
                    "Saved context {}. Sign in with quark auth login --name {}.",
                    a.name, a.name
                ),
                &a.name,
            )
        }
        ContextSub::Remove(a) => {
            if config.contexts.remove(&a.name).is_none() {
                return Err(CliError::not_found(format!(
                    "There is no context named \"{}\".",
                    a.name
                )));
            }
            if config.current.as_deref() == Some(a.name.as_str()) {
                config.current = None;
            }
            config.save()?;
            context_done(
                ctx,
                &format!(
                    "Removed context {}. Its token was not revoked; quark token delete does that.",
                    a.name
                ),
                &a.name,
            )
        }
    }
}

/// Context changes are local: people get a sentence, programs get `{"context": name}`.
fn context_done(ctx: &Ctx, sentence: &str, name: &str) -> Result<i32> {
    match ctx.out.format {
        Format::Table => print_stdout(&format!("{sentence}\n"))?,
        Format::Name => print_stdout(&format!("{name}\n"))?,
        _ => ctx
            .out
            .emit(&json!({"context": name}), |_| Ok(String::new()))?,
    }
    Ok(exit::OK)
}
