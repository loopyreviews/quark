//! `docs/cli.md` is the command's own help, every command and subcommand, as Markdown for the
//! documentation site. This test renders it from the clap command the binary uses and fails when
//! the committed file differs, so the reference cannot drift from `--help`.
//!
//! Rewrite it after changing the command's help:
//!
//! ```sh
//! QUARK_UPDATE_CLI_REFERENCE=1 cargo test -p quark-cli --test cli_reference
//! ```

use std::path::{Path, PathBuf};

use clap::Command;

/// The width help is wrapped at, so the file is the same on every machine.
const WIDTH: usize = 100;

fn target() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/cli.md")
}

/// Hides the values of environment variables everywhere: help would otherwise print what this
/// machine has set (`[env: QUARK_PROFILE=staging]`), which is neither stable nor anyone's business.
fn hide_env_values(cmd: Command) -> Command {
    let cmd = cmd.mut_args(|a| a.hide_env_values(true));
    let names: Vec<String> = cmd
        .get_subcommands()
        .map(|s| s.get_name().to_string())
        .collect();
    names
        .into_iter()
        .fold(cmd, |cmd, name| cmd.mut_subcommand(name, hide_env_values))
}

/// Escapes what Markdown would read as markup in running text: `<word>` would be taken for HTML
/// and `*` for emphasis. Code spans in backticks are left as they are.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_code = false;
    for c in text.chars() {
        match c {
            '`' => {
                in_code = !in_code;
                out.push(c);
            }
            '<' | '*' | '[' | ']' if !in_code => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// One command's section: its description as text, then the rest of its help in a fence.
fn section(out: &mut String, level: usize, path: &str, cmd: &mut Command) {
    let help = cmd.render_long_help().to_string();
    let help = help.trim_end();
    let (prose, rest) = match help.find("\nUsage:") {
        Some(i) => (&help[..i], &help[i + 1..]),
        None if help.starts_with("Usage:") => ("", help),
        None => (help, ""),
    };
    out.push_str(&format!("{} {path}\n\n", "#".repeat(level)));
    let prose = prose.trim();
    if !prose.is_empty() {
        out.push_str(&escape(prose));
        out.push_str("\n\n");
    }
    if !rest.is_empty() {
        let body: Vec<&str> = rest.lines().map(str::trim_end).collect();
        out.push_str("```text\n");
        out.push_str(&body.join("\n"));
        out.push_str("\n```\n\n");
    }
}

fn walk(out: &mut String, depth: usize, path: &str, cmd: &Command) {
    for sub in cmd.get_subcommands() {
        if sub.get_name() == "help" || sub.is_hide_set() {
            continue;
        }
        let path = format!("{path} {}", sub.get_name());
        // The global options are listed once, under `quark`; every section would repeat them.
        let mut sub = sub
            .clone()
            .mut_args(|a| if a.is_global_set() { a.hide(true) } else { a });
        section(out, if depth == 0 { 2 } else { 3 }, &path, &mut sub);
        walk(out, depth + 1, &path, &sub);
    }
}

fn render() -> String {
    let mut root = hide_env_values(quark_cli::cli::command())
        .term_width(WIDTH)
        .max_term_width(WIDTH);
    root.build();
    let mut out = String::from(
        "# CLI reference\n\n\
         Every `quark` command and its options, generated from the command's own help: \
         `quark <command> --help` prints the same text. The options under `quark` work with every \
         command.\n\n",
    );
    let mut top = root.clone();
    section(&mut out, 2, "quark", &mut top);
    walk(&mut out, 0, "quark", &root);
    format!("{}\n", out.trim_end())
}

#[test]
fn the_cli_reference_matches_the_help() {
    let rendered = render();
    assert!(!rendered.contains('\u{1b}'), "no terminal escapes");
    let path = target();
    if std::env::var_os("QUARK_UPDATE_CLI_REFERENCE").is_some() {
        std::fs::write(&path, &rendered).expect("write docs/cli.md");
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == rendered,
        "docs/cli.md is out of date with the command's help. Rewrite it with\n  \
         QUARK_UPDATE_CLI_REFERENCE=1 cargo test -p quark-cli --test cli_reference"
    );
}
