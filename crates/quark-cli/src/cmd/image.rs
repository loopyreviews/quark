//! `quark image` and `quark registry`.

use std::io::Write;
use std::process::{Command, Stdio};

use quark_model::{Me, Repository, Retention, Scope, ServerInfo, exit};
use reqwest::Method;
use serde_json::{Value, json};

use super::{done, list_limit, show};
use crate::Ctx;
use crate::cli::{ImageRetentionArgs, ImageSub, RegistrySub};
use crate::client::{Call, seg};
use crate::error::{CliError, Result};
use crate::input::confirm;
use crate::output::{Format, parse, print_stdout};
use crate::render;

/// Splits `owner/name` (an optional registry host in front is dropped) and checks its shape.
pub fn split_repo(raw: &str) -> Result<(String, String)> {
    let parts: Vec<&str> = raw.split('/').collect();
    let parts = if parts.len() == 3
        && (parts[0].contains('.') || parts[0].contains(':') || parts[0] == "localhost")
    {
        &parts[1..]
    } else {
        &parts[..]
    };
    match parts {
        [owner, name]
            if !owner.is_empty()
                && !name.is_empty()
                && !name.contains(':')
                && !name.contains('@') =>
        {
            Ok((owner.to_string(), name.to_string()))
        }
        _ => Err(CliError::usage(format!(
            "\"{raw}\" is not a repository; write owner/name, like ada/train."
        ))),
    }
}

fn repo_path(owner: &str, name: &str) -> String {
    format!("/images/{}/{}", seg(owner), seg(name))
}

pub fn run(ctx: &Ctx, cmd: ImageSub) -> Result<i32> {
    // A push talks to the registry and may not need an API token (--registry), so it does not
    // start from the authenticated client the other subcommands share.
    match cmd {
        ImageSub::Push(a) => crate::push::run(ctx, a),
        other => manage(ctx, &ctx.authed()?, other),
    }
}

fn manage(ctx: &Ctx, c: &crate::client::Client, cmd: ImageSub) -> Result<i32> {
    match cmd {
        ImageSub::Push(a) => crate::push::run(ctx, a),
        ImageSub::List(a) => {
            let call = Call::get("/images").query_opt("user", a.user.as_deref());
            let v = c.list(call, list_limit(ctx, &a.list), a.list.cursor.clone())?;
            show(ctx, &v, render::repositories)
        }
        ImageSub::Get(a) => {
            let (o, n) = split_repo(&a.repository)?;
            show(ctx, &c.get(&repo_path(&o, &n))?, render::repository)
        }
        ImageSub::Tags(a) => {
            let (o, n) = split_repo(&a.repository)?;
            show(
                ctx,
                &c.get(&format!("{}/tags", repo_path(&o, &n)))?,
                render::tags,
            )
        }
        ImageSub::Delete(a) => {
            let (repo, tag) = match a.reference.rsplit_once(':') {
                Some((r, t)) if !t.contains('/') => (r.to_string(), Some(t.to_string())),
                _ => (a.reference.clone(), None),
            };
            let (o, n) = split_repo(&repo)?;
            let (path, question, sentence) = match &tag {
                Some(t) => (
                    format!("{}/tags/{}", repo_path(&o, &n), seg(t)),
                    format!("Delete the tag {o}/{n}:{t}?"),
                    format!("Deleted {o}/{n}:{t}."),
                ),
                None => (
                    repo_path(&o, &n),
                    format!("Delete the repository {o}/{n} and every tag in it?"),
                    format!("Deleted the repository {o}/{n}."),
                ),
            };
            confirm(&ctx.out, a.yes.yes, &question)?;
            c.send(Call::new(Method::DELETE, path).action(format!("delete {}", a.reference)))?;
            done(ctx, &sentence, &a.reference)
        }
        ImageSub::Retention(a) => retention(ctx, c, a),
    }
}

fn retention(ctx: &Ctx, c: &crate::client::Client, a: ImageRetentionArgs) -> Result<i32> {
    let (o, n) = split_repo(&a.repository)?;
    let path = repo_path(&o, &n);
    let changing = a.keep_last.is_some()
        || a.keep_within.is_some()
        || !a.keep_tags.is_empty()
        || a.untagged_after.is_some();
    if a.clear {
        let v = c.send(Call::new(Method::PUT, format!("{path}/retention")).json(Value::Null))?;
        return show_retention(ctx, &v);
    }
    let repo_v = c.get(&path)?;
    if !changing {
        return show_retention(ctx, &repo_v);
    }
    let repo: Repository = parse(&repo_v)?;
    // Flags change the repository's current rule; fields not given keep their values.
    let mut r = repo.retention.unwrap_or_default();
    if let Some(x) = a.keep_last {
        r.keep_last = (x > 0).then_some(x);
    }
    if let Some(x) = a.keep_within {
        r.keep_within = (x.secs() > 0).then_some(x);
    }
    if !a.keep_tags.is_empty() {
        r.keep_tags = a
            .keep_tags
            .iter()
            .filter(|t| !t.is_empty())
            .cloned()
            .collect();
    }
    if let Some(x) = a.untagged_after {
        r.untagged_after = x;
    }
    let body = serde_json::to_value(&r)
        .map_err(|e| CliError::local(format!("Could not encode the rule: {e}.")))?;
    let v = c.send(Call::new(Method::PUT, format!("{path}/retention")).json(body))?;
    show_retention(ctx, &v)
}

fn show_retention(ctx: &Ctx, repo: &Value) -> Result<i32> {
    ctx.out.emit(repo, |v| {
        let r: Repository = parse(v)?;
        Ok(match &r.retention {
            Some(rule) => format!("{}: {}.\n", r.name, render::retention_text(rule)),
            None => format!(
                "{}: the platform default applies ({}).\n",
                r.name,
                render::retention_text(&Retention::default())
            ),
        })
    })?;
    Ok(exit::OK)
}

pub fn registry(ctx: &Ctx, cmd: RegistrySub) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd {
        RegistrySub::Status => show(ctx, &c.get("/registry")?, render::registry_usage),
        RegistrySub::Gc => {
            let v = c.send(Call::post("/registry/gc").action("run garbage collection"))?;
            show(ctx, &v, render::gc_report)
        }
        RegistrySub::Login(a) => {
            let info: ServerInfo = parse(&c.get("/info")?)?;
            if !info.features.registry {
                return Err(CliError::api(
                    quark_model::ErrorCode::NotConfigured,
                    "This server has no image registry.",
                )
                .hint("Check the selected server with quark version."));
            }
            let me: Me = parse(&c.get("/auth/me")?)?;
            if let Some(t) = &me.token
                && !t.scopes.contains(&Scope::Registry)
                && !t.scopes.contains(&Scope::Admin)
            {
                return Err(CliError::api(quark_model::ErrorCode::Forbidden, "Your token does not have the registry scope, so the registry would refuse it.")
                    .hint("Sign in again with quark auth login --scope read --scope write --scope registry."));
            }
            let host = info.registry.push_host.clone();
            let user = me.user.username.clone();
            let command = format!("docker login {host} --username {user} --password-stdin");
            if info.registry.insecure {
                ctx.out.warn(&format!(
                    "{host} speaks plain HTTP: add it to \"insecure-registries\" in Docker's daemon.json first."
                ));
            }
            if a.dry_run {
                let v = json!({"registry": host, "username": user, "command": command});
                ctx.out.emit(&v, |_| {
                    Ok(format!("{command}\n(the token is passed on stdin)\n"))
                })?;
                return Ok(exit::OK);
            }
            let token = c.token().unwrap_or_default().to_string();
            let mut child = Command::new("docker")
                .args(["login", &host, "--username", &user, "--password-stdin"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| {
                    CliError::local(format!("Could not run docker: {e}."))
                        .hint("Install Docker, or use quark image push, which needs no Docker.")
                })?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(token.as_bytes()).map_err(|e| {
                    CliError::local(format!("Could not pass the token to docker: {e}."))
                })?;
            }
            let out = child
                .wait_with_output()
                .map_err(|e| CliError::local(format!("docker login failed: {e}.")))?;
            if !out.status.success() {
                return Err(CliError::local(format!(
                    "docker login {host} failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            let v = json!({"registry": host, "username": user});
            match ctx.out.format {
                Format::Table => {
                    print_stdout(&format!("Docker is signed in to {host} as {user}.\n"))?
                }
                _ => ctx.out.emit(&v, |_| Ok(String::new()))?,
            }
            Ok(exit::OK)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories() {
        assert_eq!(
            split_repo("ada/train").unwrap(),
            ("ada".into(), "train".into())
        );
        assert_eq!(
            split_repo("quark.example.com/ada/train").unwrap(),
            ("ada".into(), "train".into())
        );
        assert!(split_repo("train").is_err());
        assert!(split_repo("ada/train:1").is_err());
        assert!(split_repo("a/b/c").is_err());
    }
}
