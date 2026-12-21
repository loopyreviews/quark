//! `quark auth`, `whoami`, `token` and `profile`.

use std::time::{Duration, Instant};

use quark_model::{CreatedToken, DeviceCode, DeviceGrant, ErrorCode, Me, Scope, exit};
use reqwest::Method;
use serde_json::{Value, json};

use super::{done, list_limit, show};
use crate::Ctx;
use crate::cli::{AuthSub, LoginArgs, ProfileSub, SetupArgs, TokenSub};
use crate::client::{Call, Client, Reply, idempotency_key, seg};
use crate::config::{
    Chosen, Config, FROM_PROFILE, Profile, env_profile, free_name, name_from_server,
    normalise_server, same_server, source_words, validate_profile_name,
};
use crate::error::{CliError, Result};
use crate::input::{confirm, read_secret_from, read_secret_stdin};
use crate::output::{Details, Format, Output, Table, parse, print_stdout};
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

/// Where a sign-in is saved.
struct Target {
    config: Config,
    /// The profile's name.
    name: String,
    server: String,
    /// The profile is new: no profile had this name.
    created: bool,
    /// The server the profile pointed at until now, when it was another one. Only a name the
    /// person gave can do that.
    replaced: Option<String>,
}

impl Target {
    fn new(config: Config, name: String, server: String) -> Target {
        let before = config.profiles.get(&name);
        Target {
            created: before.is_none(),
            replaced: before
                .filter(|p| !same_server(&p.server, &server))
                .map(|p| p.server.clone()),
            config,
            name,
            server,
        }
    }
}

/// Works out the server a sign-in is for and the profile it is saved in.
///
/// The rule that matters: signing in to one server never replaces the sign-in to another unless
/// the person named the profile for it. So with no name given, a server that already has a
/// profile keeps it, and a server seen for the first time gets a profile of its own, named after
/// its host. `QUARK_PROFILE` is ambient, not a decision about this sign-in: it names the new
/// profile when there is no such profile yet, and is otherwise only used when it already points
/// at this server.
fn target(ctx: &Ctx, server: Option<&str>, name: Option<&str>) -> Result<Target> {
    let config = ctx.config()?;
    // `--name` is the older spelling of `--profile` on these commands.
    let named = name.or(ctx.global.profile.as_deref());
    let selected = config.selected(None);
    let selected_profile = selected
        .as_ref()
        .and_then(|s| Some((s, config.profiles.get(&s.name)?)));
    let server = match server {
        Some(s) => normalise_server(s)?,
        None => {
            let known = match named {
                Some(n) => config.profiles.get(n),
                None => selected_profile.map(|(_, p)| p),
            };
            match known {
                Some(p) => p.server.clone(),
                None => match std::env::var("QUARK_SERVER")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                {
                    Some(s) => normalise_server(&s)?,
                    None => {
                        return Err(CliError::usage("Which server? Pass --server.").hint(
                            "For example: quark auth login --server https://quark.example.com",
                        ));
                    }
                },
            }
        }
    };
    let name = if let Some(n) = named {
        n.to_string()
    } else if let Some(s) = selected
        .as_ref()
        .filter(|s| matches!(s.from, Chosen::Env(_)) && !config.profiles.contains_key(&s.name))
    {
        s.name.clone()
    } else if let Some((s, _)) = selected_profile.filter(|(_, p)| same_server(&p.server, &server)) {
        s.name.clone()
    } else if let Some((n, _)) = config
        .profiles
        .iter()
        .find(|(_, p)| same_server(&p.server, &server))
    {
        n.clone()
    } else {
        free_name(&config, &name_from_server(&server))
    };
    if !config.profiles.contains_key(&name) {
        validate_profile_name(&name)?;
    }
    Ok(Target::new(config, name, server))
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
    let target = target(ctx, a.server.as_deref(), a.profile_name.as_deref())?;
    let anon = Client::new(&target.server, None, ctx.agent().map(str::to_string))?;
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
    finish_login(ctx, target, token, token_id, !a.no_use)
}

/// Checks a new token against the server, saves it in the profile and prints who it belongs to.
fn finish_login(
    ctx: &Ctx,
    target: Target,
    token: String,
    token_id: Option<String>,
    make_current: bool,
) -> Result<i32> {
    let Target {
        mut config,
        name,
        server,
        created,
        replaced,
    } = target;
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
    let entry = Profile {
        server: server.clone(),
        token: Some(token),
        username: Some(me.user.username.clone()),
        token_id: token_id.or_else(|| me.token.as_ref().map(|t| t.id.clone())),
    };
    let was_current = config.current.as_deref() == Some(name.as_str());
    config.profiles.insert(name.clone(), entry);
    if make_current || config.current.is_none() {
        config.current = Some(name.clone());
    }
    config.save()?;

    // Where the sign-in went is not in the API's document on stdout, and a second server is
    // exactly when it matters, so the line is printed whoever is reading.
    let mut line = format!(
        "Signed in as {} on {server} ({}profile {name}",
        me.user.username,
        if created { "new " } else { "" }
    );
    match config.current.as_deref() {
        Some(current) if current == name => {
            if !was_current {
                line.push_str(", now current");
            }
        }
        Some(current) => line.push_str(&format!("; the current profile is still {current}")),
        None => {}
    }
    line.push_str(").");
    if let Some(before) = replaced {
        line.push_str(&format!(
            " The profile pointed at {before} before; the token for it was forgotten here, not revoked."
        ));
    }
    ctx.out.status(&line);
    if config.current.as_deref() == Some(name.as_str()) {
        warn_if_overridden(ctx, &name);
    }
    show(ctx, &v, render::me)
}

/// Says so when the environment keeps this shell on another profile than the one just made
/// current, which would otherwise look like the change did nothing.
fn warn_if_overridden(ctx: &Ctx, name: &str) {
    if let Some((var, other)) = env_profile()
        && other != name
    {
        ctx.out.warn(&format!(
            "{var} is set to {other}, so commands in this shell still use profile {other}."
        ));
    }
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
    let target = target(ctx, a.server.as_deref(), a.profile_name.as_deref())?;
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
    let anon = Client::new(&target.server, None, ctx.agent().map(str::to_string))?;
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
    finish_login(ctx, target, created.secret, Some(created.token.id), true)
}

fn logout(ctx: &Ctx) -> Result<i32> {
    let r = ctx.resolved()?;
    if r.token.is_none() {
        return Err(CliError::usage(format!(
            "No sign-in to {} is saved here, so there is nothing to sign out of.",
            r.server
        )));
    }
    if r.token_source != FROM_PROFILE {
        return Err(CliError::usage(format!(
            "The token comes from {}, not from a saved profile, so there is nothing to sign out of here.",
            r.token_source
        ))
        .hint("Unset QUARK_TOKEN or QUARK_TOKEN_FILE; revoke the token with quark token delete if it should stop working."));
    }
    let Some(name) = r.profile.clone() else {
        return Err(CliError::usage("No profile is selected."));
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
    if let Some(e) = config.profiles.get_mut(&name) {
        e.token = None;
        e.token_id = None;
        e.username = None;
    }
    config.save()?;
    // `context` is the field's name from before profiles; it stays for the scripts that read it.
    let v = json!({"profile": name, "context": name, "server": r.server, "revoked": revoked});
    ctx.out.emit(&v, |_| {
        Ok(format!("Signed out of {} (profile {name}).\n", r.server))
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
    // `context` is the field's name from before profiles; it stays for the scripts that read it.
    let v = json!({
        "profile": r.profile, "context": r.profile, "server": r.server,
        "server_source": r.server_source, "token_source": r.token_source,
        "agent": ctx.agent(), "me": me,
    });
    let color = ctx.out.color;
    ctx.out.emit(&v, |v| {
        let me: Me = parse(&v["me"])?;
        let mut d = Details::new(color);
        let profile = r.profile.as_deref();
        d.add(
            "server",
            format!(
                "{} (from {})",
                r.server,
                source_words(r.server_source, profile)
            ),
        );
        d.opt("profile", r.profile.clone());
        d.add(
            "user",
            format!("{} ({})", me.user.username, me.user.role.as_str()),
        );
        d.add(
            "token",
            format!("from {}", source_words(r.token_source, profile)),
        );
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
    let r = ctx.resolved()?;
    let c = ctx.authed()?;
    let v = c.get("/auth/me")?;
    let color = ctx.out.color;
    // With more than one server, who you are depends on where: the table says which. JSON stays
    // the API's document.
    let profile = r
        .profile
        .as_deref()
        .filter(|_| r.token_source == FROM_PROFILE);
    ctx.out
        .emit(&v, |v| render::me_on(color, v, &r.server, profile))?;
    Ok(exit::OK)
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

pub fn profile(ctx: &Ctx, cmd: ProfileSub) -> Result<i32> {
    let mut config = ctx.config()?;
    match cmd {
        ProfileSub::List => {
            // "Current" is the profile commands use here and now, so --profile and QUARK_PROFILE
            // count: that is what a person looking at the list wants to know.
            let selected = config.selected(ctx.global.profile.as_deref());
            let current = selected
                .as_ref()
                .map(|s| s.name.as_str())
                .filter(|n| config.profiles.contains_key(*n));
            let items: Vec<Value> = config
                .profiles
                .iter()
                .map(|(name, e)| {
                    json!({
                        "name": name, "server": e.server, "username": e.username,
                        "signed_in": e.token.is_some(), "current": current == Some(name.as_str()),
                    })
                })
                .collect();
            let v = json!({"current": current, "items": items});
            match &selected {
                Some(s) if current.is_none() && s.from != Chosen::Saved => ctx.out.warn(&format!(
                    "{} names \"{}\", which is not a profile.",
                    chosen_by(s.from),
                    s.name
                )),
                Some(s) if s.from != Chosen::Saved && config.current.as_deref() != current => {
                    ctx.out.note(&format!(
                        "{} selects {} here; the saved current profile is {}.",
                        chosen_by(s.from),
                        s.name,
                        config.current.as_deref().unwrap_or("not set")
                    ));
                }
                _ => {}
            }
            let color = ctx.out.color;
            ctx.out.emit(&v, |v| {
                let empty = Vec::new();
                let items = v["items"].as_array().unwrap_or(&empty);
                if items.is_empty() {
                    return Ok(
                        "No profiles. Add one with quark auth login --server <url>.\n".into(),
                    );
                }
                let mut t = Table::new(color, &["", "NAME", "SERVER", "USER", "SIGNED IN"]);
                for i in items {
                    let signed_in = i["signed_in"] == true;
                    t.row(vec![
                        if i["current"] == true {
                            "*".into()
                        } else {
                            String::new()
                        },
                        i["name"].as_str().unwrap_or("").into(),
                        i["server"].as_str().unwrap_or("").into(),
                        i["username"].as_str().unwrap_or("-").into(),
                        if signed_in { "yes" } else { "no" }.into(),
                    ]);
                }
                Ok(t.render())
            })?;
            Ok(exit::OK)
        }
        ProfileSub::Current => {
            let Some(s) = config.selected(ctx.global.profile.as_deref()) else {
                return Err(CliError::not_found("No profile is selected.").hint(
                    if config.profiles.is_empty() {
                        "Sign in with quark auth login --server <url>.".to_string()
                    } else {
                        "Choose one with quark profile use <name>; quark profile list shows them."
                            .to_string()
                    },
                ));
            };
            if !config.profiles.contains_key(&s.name) {
                return Err(config.no_such_profile(&s.name));
            }
            // A name for a prompt or a script: one line, also through a pipe, unless a document
            // was asked for.
            match super::url_format(ctx) {
                Format::Json | Format::Yaml => {
                    let entry = &config.profiles[&s.name];
                    let v = json!({
                        "name": s.name, "server": entry.server, "username": entry.username,
                        "signed_in": entry.token.is_some(),
                    });
                    Output {
                        format: super::url_format(ctx),
                        ..ctx.out.clone()
                    }
                    .emit(&v, |_| Ok(String::new()))?;
                }
                _ => print_stdout(&format!("{}\n", s.name))?,
            }
            Ok(exit::OK)
        }
        ProfileSub::Use(a) => {
            if !config.profiles.contains_key(&a.name) {
                return Err(config.no_such_profile(&a.name));
            }
            config.current = Some(a.name.clone());
            config.save()?;
            warn_if_overridden(ctx, &a.name);
            profile_done(
                ctx,
                &config,
                &format!("Now using profile {}.", a.name),
                &a.name,
            )
        }
        ProfileSub::Add(a) => {
            validate_profile_name(&a.name)?;
            let server = normalise_server(&a.server)?;
            if a.token_stdin {
                let t = read_secret_stdin(&ctx.out, "API token", false)?
                    .trim()
                    .to_string();
                if t.is_empty() {
                    return Err(CliError::usage("The token on stdin is empty."));
                }
                let target = Target::new(config, a.name, server);
                return finish_login(ctx, target, t, None, a.use_it);
            }
            let entry = config.profiles.entry(a.name.clone()).or_default();
            if entry.server != server {
                // A token belongs to the server that issued it; never keep it for another.
                *entry = Profile {
                    server,
                    ..Default::default()
                };
            }
            if a.use_it || config.current.is_none() {
                config.current = Some(a.name.clone());
            }
            config.save()?;
            profile_done(
                ctx,
                &config,
                &format!(
                    "Saved profile {}. Sign in with quark auth login --profile {}.",
                    a.name, a.name
                ),
                &a.name,
            )
        }
        ProfileSub::Rename(a) => {
            if !config.profiles.contains_key(&a.old) {
                return Err(config.no_such_profile(&a.old));
            }
            if a.old == a.new {
                return Err(CliError::usage(format!(
                    "The profile is already named {}.",
                    a.old
                )));
            }
            validate_profile_name(&a.new)?;
            if config.profiles.contains_key(&a.new) {
                return Err(CliError::conflict(format!(
                    "There is already a profile named \"{}\".",
                    a.new
                ))
                .hint(format!(
                    "Choose another name, or remove it first with quark profile remove {}.",
                    a.new
                )));
            }
            let entry = config.profiles.remove(&a.old).unwrap_or_default();
            config.profiles.insert(a.new.clone(), entry);
            // The current profile stays the current profile under its new name.
            if config.current.as_deref() == Some(a.old.as_str()) {
                config.current = Some(a.new.clone());
            }
            config.save()?;
            if let Some((var, named)) = env_profile()
                && named == a.old
            {
                ctx.out.warn(&format!(
                    "{var} still names {}; set it to {}.",
                    a.old, a.new
                ));
            }
            profile_done(
                ctx,
                &config,
                &format!("Renamed profile {} to {}.", a.old, a.new),
                &a.new,
            )
        }
        ProfileSub::Remove(a) => {
            if config.profiles.remove(&a.name).is_none() {
                return Err(config.no_such_profile(&a.name));
            }
            // Removing the current profile leaves none current. Picking another would point
            // later commands at a different server without anyone having chosen it.
            let was_current = config.current.as_deref() == Some(a.name.as_str());
            if was_current {
                config.current = None;
            }
            config.save()?;
            let mut sentence = format!(
                "Removed profile {}. Its token was not revoked; quark token delete does that.",
                a.name
            );
            if was_current && !config.profiles.is_empty() {
                sentence.push_str(
                    " No profile is current now: choose one with quark profile use <name>.",
                );
            }
            profile_done(ctx, &config, &sentence, &a.name)
        }
    }
}

/// How a profile was chosen, to start a sentence with.
fn chosen_by(from: Chosen) -> &'static str {
    match from {
        Chosen::Flag => "--profile",
        Chosen::Env(var) => var,
        Chosen::Saved => "The configuration file",
    }
}

/// Profile changes are local: people get a sentence, programs get the profile's name and the
/// profile that is current afterwards. `context` repeats `profile` for scripts from before the
/// rename.
fn profile_done(ctx: &Ctx, config: &Config, sentence: &str, name: &str) -> Result<i32> {
    match ctx.out.format {
        Format::Table => print_stdout(&format!("{sentence}\n"))?,
        Format::Name => print_stdout(&format!("{name}\n"))?,
        _ => ctx.out.emit(
            &json!({"profile": name, "context": name, "current": config.current}),
            |_| Ok(String::new()),
        )?,
    }
    Ok(exit::OK)
}
