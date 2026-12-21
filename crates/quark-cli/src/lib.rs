//! The `quark` command, as a library so tests can reach its parser and pieces.
//!
//! [`main_with_args`] is the whole program: parse, run one command, print the result or the
//! error, and return the exit status. The modules:
//!
//! - [`cli`]: every command and flag, with help text.
//! - [`client`]: the HTTP client with retries and idempotency keys.
//! - [`config`]: profiles (servers and their credentials) on disk.
//! - [`output`] and [`render`]: tables for people, the API's JSON for programs.
//! - [`spec`]: job and service specs from flags and files.
//! - [`push`]: `quark image push`, a registry client that needs no Docker daemon.
//! - [`skills`]: installing the shipped agent skills.
//! - [`explain`]: reference text built into the binary.
//! - [`update`]: `quark update`, and the check for a newer release that commands start.

// `CliError` carries the whole API error document (code, message, hint, violations, request id),
// so it is larger than clippy likes in a `Result`. Each command returns at most one error, once,
// on its way to exiting: boxing it would cost every call site clarity and buy nothing measurable.
#![allow(clippy::result_large_err)]

use std::ffi::OsString;

pub mod agent;
pub mod cli;
pub mod client;
mod cmd;
pub mod config;
pub mod error;
pub mod explain;
mod help;
pub mod input;
pub mod output;
pub mod push;
pub mod render;
pub mod skills;
pub mod spec;
pub mod update;

use clap::error::ErrorKind;

use crate::cli::{Cli, Global};
use crate::client::Client;
use crate::config::{Config, Resolved};
use crate::error::{CliError, Result};
use crate::output::Output;

/// Everything a command needs: the global flags, where output goes, and the credentials.
pub struct Ctx {
    pub global: Global,
    pub out: Output,
    agent: Option<String>,
}

impl Ctx {
    pub fn new(global: Global, out: Output) -> Ctx {
        let agent = agent::detect(global.agent.as_deref());
        Ctx { global, out, agent }
    }

    /// The coding agent running the command, if any.
    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    pub fn config(&self) -> Result<Config> {
        Config::load()
    }

    /// The server and token to use, from flags, environment and the configuration file.
    pub fn resolved(&self) -> Result<Resolved> {
        config::resolve(&self.config()?, self.global.profile.as_deref())
    }

    /// A client for the resolved server; it may have no token.
    pub fn client(&self) -> Result<Client> {
        let r = self.resolved()?;
        Client::new(&r.server, r.token, self.agent.clone())
    }

    /// A client that has a token; without one the command stops before sending anything.
    pub fn authed(&self) -> Result<Client> {
        let r = self.resolved()?;
        if r.token.is_none() {
            return Err(CliError::unauthenticated(format!(
                "You are not signed in to {}.",
                r.server
            ))
            .hint("Run quark auth login, or set QUARK_TOKEN."));
        }
        Client::new(&r.server, r.token, self.agent.clone())
    }
}

/// True when the raw arguments ask for JSON output, for errors raised before parsing finishes.
fn wants_json(args: &[OsString]) -> bool {
    let mut prev_o = false;
    for a in args.iter().map(|a| a.to_string_lossy()) {
        if a == "--" {
            break;
        }
        if a == "--json" || a == "--output=json" || a == "-ojson" || (prev_o && a == "json") {
            return true;
        }
        prev_o = a == "-o" || a == "--output";
    }
    false
}

/// Runs the command line and returns the exit status.
pub fn main_with_args(args: Vec<OsString>) -> i32 {
    // Parse with the full command tree, help table included, so --help shows all of it.
    let cli = match cli::command()
        .try_get_matches_from(&args)
        .and_then(|m| <Cli as clap::FromArgMatches>::from_arg_matches(&m))
    {
        Ok(cli) => cli,
        Err(e) => return parse_error(e, &args),
    };
    let out = Output::detect(cli.global.output, cli.global.json, cli.global.no_color);
    let json_errors = out.json_errors();
    // Ctrl-C during a wait or a stream: say that nothing was cancelled, in the agreed shape.
    let _ = ctrlc::set_handler(move || {
        CliError::interrupted().print(json_errors, false);
        std::process::exit(quark_model::exit::INTERRUPTED);
    });
    let ctx = Ctx::new(cli.global, out);
    // Before the command: what a background update did, and today's check for a newer release.
    update::before_command(&cli.command, &ctx.out);
    match cmd::run(&ctx, cli.command) {
        Ok(code) => code,
        Err(e) => {
            let color = ctx.out.stderr_tty
                && !ctx.global.no_color
                && std::env::var_os("NO_COLOR").is_none();
            e.print(ctx.out.json_errors(), color);
            e.exit
        }
    }
}

/// Help and version go to stdout with exit 0. Every other parse failure is a usage error
/// (exit 2): clap's own text for people, the API's error shape for programs.
fn parse_error(e: clap::Error, args: &[OsString]) -> i32 {
    match e.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            let _ = e.print();
            return 0;
        }
        _ => {}
    }
    use std::io::IsTerminal;
    let json = wants_json(args) || !std::io::stdout().is_terminal();
    if !json
        || e.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            && std::io::stderr().is_terminal()
    {
        let _ = e.print();
        return quark_model::exit::USAGE;
    }
    let text = e.render().to_string();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines
        .next()
        .unwrap_or("The command line is not valid.")
        .trim_start_matches("error: ")
        .to_string();
    let usage: Vec<&str> = lines
        .filter(|l| l.trim_start().starts_with("Usage:") || l.starts_with("  "))
        .collect();
    let mut message = first;
    if !message.ends_with('.') {
        message.push('.');
    }
    let mut err = CliError::usage(message);
    let path: Vec<String> = args
        .iter()
        .skip(1)
        .map(|a| a.to_string_lossy().to_string())
        .take_while(|a| !a.starts_with('-'))
        .collect();
    err.hint = Some(format!(
        "{}Run quark {}--help for the flags and examples.",
        usage
            .iter()
            .map(|u| format!("{} ", u.trim()))
            .collect::<String>(),
        path.iter().map(|p| format!("{p} ")).collect::<String>()
    ));
    err.print(true, false);
    quark_model::exit::USAGE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_spotted_before_parsing() {
        let a = |s: &str| s.split(' ').map(OsString::from).collect::<Vec<_>>();
        assert!(wants_json(&a("quark job get x --json")));
        assert!(wants_json(&a("quark -o json job get x")));
        assert!(wants_json(&a("quark job get --output=json")));
        assert!(!wants_json(&a("quark job submit -- echo --json")));
        assert!(!wants_json(&a("quark job get x")));
    }

    #[test]
    fn the_command_line_is_well_formed() {
        cli::command().debug_assert();
    }
}
