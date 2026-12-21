//! `quark secret` and `quark volume`.

use quark_model::ids::validate_name;
use quark_model::platform::SECRET_MAX_BYTES;
use reqwest::Method;
use serde_json::json;

use super::{done, show};
use crate::Ctx;
use crate::cli::{SecretSub, VolumeSub};
use crate::client::{Call, seg};
use crate::error::{CliError, Result};
use crate::input::{confirm, read_secret_from, read_secret_stdin};
use crate::render;

pub fn secret(ctx: &Ctx, cmd: SecretSub) -> Result<i32> {
    match cmd {
        SecretSub::Set(a) => {
            validate_name("secret name", &a.name).map_err(|e| CliError::usage(format!("{e}.")))?;
            let value = match read_secret_from(
                a.from_file.as_deref(),
                a.from_env.as_deref(),
                a.keep_newline,
            )? {
                Some(v) => v,
                None => read_secret_stdin(&ctx.out, "secret value", a.keep_newline)?,
            };
            if value.is_empty() {
                return Err(CliError::usage("The secret value is empty.")
                    .hint("Pipe the value in on stdin, or use --from-file or --from-env."));
            }
            if value.len() > SECRET_MAX_BYTES {
                return Err(CliError::usage(format!(
                    "The secret value is {} bytes; the most is {SECRET_MAX_BYTES}.",
                    value.len()
                )));
            }
            let c = ctx.authed()?;
            let v = c.send(
                Call::new(Method::PUT, format!("/secrets/{}", seg(&a.name)))
                    .json(json!({ "value": value })),
            )?;
            show(ctx, &v, render::secret)
        }
        SecretSub::List => {
            let c = ctx.authed()?;
            show(ctx, &c.get("/secrets")?, render::secrets)
        }
        SecretSub::Delete(a) => {
            let c = ctx.authed()?;
            confirm(&ctx.out, a.yes.yes, &format!("Delete secret {}?", a.name))?;
            c.send(
                Call::new(Method::DELETE, format!("/secrets/{}", seg(&a.name)))
                    .action(format!("delete the secret {}", a.name)),
            )?;
            done(ctx, &format!("Deleted secret {}.", a.name), &a.name)
        }
    }
}

pub fn volume(ctx: &Ctx, cmd: VolumeSub) -> Result<i32> {
    let c = ctx.authed()?;
    match cmd {
        VolumeSub::List => show(ctx, &c.get("/volumes")?, render::volumes),
        VolumeSub::Delete(a) => {
            confirm(
                &ctx.out,
                a.yes.yes,
                &format!("Delete volume {} and all its data?", a.name),
            )?;
            c.send(
                Call::new(Method::DELETE, format!("/volumes/{}", seg(&a.name)))
                    .action(format!("delete the volume {}", a.name)),
            )?;
            done(ctx, &format!("Deleted volume {}.", a.name), &a.name)
        }
    }
}
