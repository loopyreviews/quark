//! Every command explains itself: a summary, a paragraph and examples, and the whole help text is
//! kept in a snapshot so a change to it shows up in review.
//!
//! `UPDATE_SNAPSHOTS=1 cargo test -p quark-cli --test help` rewrites the snapshot.

use clap::Command;

/// Every command with its full path, depth first, without clap's own `help` commands.
fn walk(cmd: &Command, path: &str, out: &mut Vec<(String, Command)>) {
    for sub in cmd.get_subcommands() {
        if sub.get_name() == "help" {
            continue;
        }
        let p = format!("{path} {}", sub.get_name());
        out.push((p.clone(), sub.clone()));
        walk(sub, &p, out);
    }
}

fn all() -> Vec<(String, Command)> {
    let mut root = quark_cli::cli::command();
    root.build();
    let mut out = vec![("quark".to_string(), root.clone())];
    walk(&root, "quark", &mut out);
    out
}

#[test]
fn every_command_has_a_summary_a_paragraph_and_examples() {
    let mut missing = Vec::new();
    for (path, cmd) in all() {
        let mut cmd = cmd;
        let about = cmd.get_about().map(|s| s.to_string()).unwrap_or_default();
        let long = cmd
            .get_long_about()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let after = cmd
            .get_after_long_help()
            .or(cmd.get_after_help())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let leaf = !cmd.has_subcommands();
        if about.trim().is_empty() {
            missing.push(format!("{path}: no summary"));
        }
        if leaf && long.trim().is_empty() {
            missing.push(format!("{path}: no paragraph"));
        }
        if !after.contains("Examples:") {
            missing.push(format!("{path}: no examples"));
        }
        // Rendering must not panic either.
        let _ = cmd.render_long_help();
    }
    assert!(
        missing.is_empty(),
        "commands with incomplete help:\n{}",
        missing.join("\n")
    );
}

#[test]
fn help_snapshot() {
    let mut text = String::new();
    for (path, cmd) in all() {
        let mut cmd = cmd.term_width(100);
        text.push_str(&format!("===== {path} --help\n"));
        text.push_str(&cmd.render_long_help().to_string());
        text.push('\n');
    }
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/help.txt");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&file, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&file).unwrap_or_default();
    if want != text {
        let first = want
            .lines()
            .zip(text.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(want.lines().count().min(text.lines().count()));
        panic!(
            "the help text changed (first difference at line {}); run UPDATE_SNAPSHOTS=1 cargo test -p quark-cli --test help and review the diff",
            first + 1
        );
    }
}
