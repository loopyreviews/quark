//! The skills, the examples and the user guide are checked against the real command and the
//! model's own types, so a change to either that breaks something written for people or agents
//! fails here first.
//!
//! - Every `quark ...` command line in the Markdown under `skills/`, `examples/` and
//!   `docs/guide/` (and in the root README) is pulled out of fenced shell blocks and inline code,
//!   split the way a shell would, and parsed by the command's own parser. A line that is
//!   deliberately not a real command ends with the comment `# illustrative` and is skipped.
//! - Commands in the comments of example files (`# quark apply -f ...`) are checked the same way.
//! - Every manifest and spec file under `examples/`, and every YAML block in the Markdown, is
//!   decoded with the model's types and validated with `Manifest::validate`, `JobSpec::validate`,
//!   `ServiceSpec::validate` and the rest. A YAML block that is only part of a spec is fenced as
//!   "```yaml fragment" and skipped.
//! - The example shipped inside the `quark-pipelines` skill is the same as `examples/`.
//! - The training example's stages are run, in the manifest's order with the manifest's
//!   arguments, on a directory standing for its volume. A stage that mounts the volume read-only
//!   has to leave it untouched.
//! - Each example manifest goes through `quark apply --dry-run` and each service file through
//!   `quark service create --dry-run`, against a fake API, so the command's own reading of the
//!   files is covered too.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use clap::error::ErrorKind;
use serde_json::{Value, json};

use quark_model::{ControlSpec, DashboardSpec, JobSpec, Manifest, ServiceSpec, Violation};
use support::{Fake, Quark, Reply};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Files under `dir` (relative to the repository root), recursively, sorted.
fn files(dir: &str, keep: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    fn walk(dir: &Path, keep: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "__pycache__" {
                continue;
            }
            if p.is_dir() {
                walk(&p, keep, out);
            } else if keep(&p) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&root().join(dir), keep, &mut out);
    out.sort();
    out
}

fn rel(p: &Path) -> String {
    p.strip_prefix(root())
        .unwrap_or(p)
        .to_string_lossy()
        .replace("/crates/quark-cli/../..", "")
}

fn ext(p: &Path, e: &[&str]) -> bool {
    p.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| e.contains(&x))
}

fn markdown() -> Vec<PathBuf> {
    let md = |p: &Path| ext(p, &["md"]);
    let mut all = files("skills", &md);
    all.extend(files("examples", &md));
    all.extend(files("docs/guide", &md));
    all.push(root().join("README.md"));
    all
}

// ---------------------------------------------------------------------------------------------
// Pulling commands out of shell text
// ---------------------------------------------------------------------------------------------

/// A shell word or an operator that ends a simple command.
#[derive(Debug, PartialEq)]
enum Tok {
    Word(String),
    Op,
}

/// Splits shell text into words and operators the way sh would, closely enough for the command
/// lines in documentation: quotes, backslashes, comments, `|`, `||`, `&&`, `;`, `&`, groups in
/// parentheses, and redirections (dropped with their target). The text of every `$(...)` is
/// returned separately, to be searched for commands too.
fn tokenize(text: &str) -> (Vec<Tok>, Vec<String>) {
    let chars: Vec<char> = text.chars().collect();
    let mut toks = Vec::new();
    let mut subs = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut skip_next_word = false;
    let mut i = 0;

    fn substitution(chars: &[char], start: usize) -> (String, usize) {
        // `start` is just past "$(". Returns the inner text and the index past the ")".
        let mut depth = 1;
        let mut j = start;
        let mut quote: Option<char> = None;
        while j < chars.len() {
            let c = chars[j];
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None => match c {
                    '\'' | '"' => quote = Some(c),
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            return (chars[start..j].iter().collect(), j + 1);
                        }
                    }
                    _ => {}
                },
            }
            j += 1;
        }
        (chars[start..].iter().collect(), chars.len())
    }

    macro_rules! finish {
        () => {
            if in_word {
                if skip_next_word {
                    skip_next_word = false;
                } else {
                    toks.push(Tok::Word(std::mem::take(&mut word)));
                }
                word.clear();
                in_word = false;
            }
        };
    }

    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' => {
                in_word = true;
                let end = chars[i + 1..]
                    .iter()
                    .position(|&x| x == '\'')
                    .map(|p| i + 1 + p)
                    .unwrap_or(chars.len());
                word.extend(&chars[i + 1..end]);
                i = end + 1;
            }
            '"' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        word.push(chars[i + 1]);
                        i += 2;
                    } else if chars[i] == '$' && chars.get(i + 1) == Some(&'(') {
                        let (inner, next) = substitution(&chars, i + 2);
                        subs.push(inner);
                        word.push_str("SUBSTITUTION");
                        i = next;
                    } else {
                        word.push(chars[i]);
                        i += 1;
                    }
                }
                i += 1;
            }
            '\\' => {
                // A backslash before a newline joins the lines; before anything else it quotes it.
                if let Some(&n) = chars.get(i + 1)
                    && n != '\n'
                {
                    in_word = true;
                    word.push(n);
                }
                i += 2;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                in_word = true;
                let (inner, next) = substitution(&chars, i + 2);
                subs.push(inner);
                word.push_str("SUBSTITUTION");
                i = next;
            }
            '#' if !in_word => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            ' ' | '\t' => {
                finish!();
                i += 1;
            }
            '\n' | ';' | '(' | ')' => {
                finish!();
                toks.push(Tok::Op);
                i += 1;
            }
            '|' | '&' => {
                // `2>&1` is handled with `>` below; here `&`, `&&`, `|`, `||`.
                finish!();
                toks.push(Tok::Op);
                i += if chars.get(i + 1) == Some(&c) { 2 } else { 1 };
            }
            '>' | '<' => {
                // A redirection: drop it and its target. A number right before it is its fd.
                if in_word && word.chars().all(|d| d.is_ascii_digit()) {
                    word.clear();
                    in_word = false;
                }
                finish!();
                i += 1;
                while i < chars.len() && matches!(chars[i], '>' | '<') {
                    i += 1;
                }
                if chars.get(i) == Some(&'&') {
                    // 2>&1: the target is a descriptor, part of the same word.
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    skip_next_word = true;
                }
            }
            _ => {
                in_word = true;
                word.push(c);
                i += 1;
            }
        }
    }
    if in_word && !skip_next_word {
        toks.push(Tok::Word(word));
    }
    (toks, subs)
}

/// Every `quark` command in shell text: its arguments after `quark`.
fn quark_commands(text: &str) -> Vec<Vec<String>> {
    let (toks, subs) = tokenize(text);
    let mut out = Vec::new();
    let mut cmd: Vec<String> = Vec::new();
    let flush = |cmd: &mut Vec<String>, out: &mut Vec<Vec<String>>| {
        // Skip leading VAR=value assignments and shell keywords, then look for `quark`.
        let start = cmd
            .iter()
            .position(|w| {
                !(w.contains('=')
                    && w.split('=').next().is_some_and(|k| {
                        !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    }))
                    && !matches!(
                        w.as_str(),
                        "then" | "do" | "else" | "time" | "!" | "exec" | "if" | "while" | "until"
                    )
            })
            .unwrap_or(cmd.len());
        if cmd.get(start).map(String::as_str) == Some("quark") {
            out.push(cmd[start + 1..].to_vec());
        }
        cmd.clear();
    };
    for t in toks {
        match t {
            Tok::Word(w) => cmd.push(w),
            Tok::Op => flush(&mut cmd, &mut out),
        }
    }
    flush(&mut cmd, &mut out);
    for s in subs {
        out.extend(quark_commands(&s));
    }
    out
}

/// Where a command came from, for messages.
struct Found {
    place: String,
    args: Vec<String>,
    /// From inline code in prose, which may name a command group without a subcommand.
    inline: bool,
}

/// The shell text of a fenced block, with lines marked `# illustrative` blanked (and counted).
fn runnable(block: &str, skipped: &mut usize) -> String {
    block
        .lines()
        .map(|l| {
            if l.trim_end().ends_with("# illustrative") {
                *skipped += 1;
                ""
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Fenced blocks of a Markdown file: (info string, first line number, content).
fn fences(text: &str) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    let mut open: Option<(String, usize, String, usize)> = None; // info, line, body, fence len
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_start();
        let ticks = t.chars().take_while(|&c| c == '`').count();
        match &mut open {
            None if ticks >= 3 => {
                open = Some((t[ticks..].trim().to_string(), n + 2, String::new(), ticks));
            }
            Some((info, at, body, len)) => {
                if ticks >= *len && t[ticks..].trim().is_empty() {
                    out.push((std::mem::take(info), *at, std::mem::take(body)));
                    open = None;
                } else {
                    body.push_str(line);
                    body.push('\n');
                }
            }
            None => {}
        }
    }
    assert!(open.is_none(), "a fenced block is not closed");
    out
}

/// Text outside fenced blocks, with its line numbers.
fn prose(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut fence = 0;
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_start();
        let ticks = t.chars().take_while(|&c| c == '`').count();
        if ticks >= 3 {
            fence = if fence == 0 { ticks } else { 0 };
            continue;
        }
        if fence == 0 {
            out.push((n + 1, line.to_string()));
        }
    }
    out
}

/// Inline code spans that start with `quark `. A span may wrap onto the next line.
fn inline_commands(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let lines = prose(text);
    let joined: Vec<(usize, char)> = lines
        .iter()
        .flat_map(|(n, l)| l.chars().chain(std::iter::once('\n')).map(move |c| (*n, c)))
        .collect();
    let mut i = 0;
    while i < joined.len() {
        if joined[i].1 == '`' {
            let ticks = joined[i..].iter().take_while(|(_, c)| *c == '`').count();
            let start = i + ticks;
            let mut j = start;
            let mut end = None;
            while j < joined.len() {
                let run = joined[j..].iter().take_while(|(_, c)| *c == '`').count();
                if run == ticks {
                    end = Some(j);
                    break;
                }
                j += run.max(1);
            }
            let Some(end) = end else { break };
            let span: String = joined[start..end]
                .iter()
                .map(|(_, c)| if *c == '\n' { ' ' } else { *c })
                .collect();
            let span = span.trim().to_string();
            if span.starts_with("quark ") || span == "quark" {
                out.push((joined[start].0, span));
            }
            i = end + ticks;
        } else {
            i += 1;
        }
    }
    out
}

const SHELL: &[&str] = &["", "sh", "bash", "shell", "console", "zsh"];

fn all_commands(skipped: &mut usize) -> Vec<Found> {
    let mut found = Vec::new();
    for f in markdown() {
        let text = std::fs::read_to_string(&f).unwrap();
        for (info, line, body) in fences(&text) {
            let lang = info.split_whitespace().next().unwrap_or("");
            if !SHELL.contains(&lang) {
                continue;
            }
            for args in quark_commands(&runnable(&body, skipped)) {
                found.push(Found {
                    place: format!("{} (block at line {line})", rel(&f)),
                    args,
                    inline: false,
                });
            }
        }
        for (line, span) in inline_commands(&text) {
            for args in quark_commands(&span) {
                found.push(Found {
                    place: format!("{}:{line} `{span}`", rel(&f)),
                    args,
                    inline: true,
                });
            }
        }
    }
    // Commands in the comments of example files: `#   quark apply -f pipeline.yaml --dry-run`.
    let commented = |p: &Path| {
        ext(p, &["yaml", "yml", "py", "sh"]) || p.file_name().is_some_and(|n| n == "Dockerfile")
    };
    let mut sources = files("examples", &commented);
    sources.extend(files("skills", &commented));
    for f in sources {
        let text = std::fs::read_to_string(&f).unwrap();
        let mut pending = String::new();
        let mut at = 0;
        for (n, line) in text.lines().enumerate() {
            let t = line.trim_start();
            let Some(c) = t.strip_prefix('#') else {
                pending.clear();
                continue;
            };
            let c = c.trim();
            if pending.is_empty() && !c.starts_with("quark ") {
                continue;
            }
            if pending.is_empty() {
                at = n + 1;
            }
            pending.push_str(c.trim_end_matches('\\'));
            pending.push(' ');
            if !c.ends_with('\\') {
                for args in quark_commands(&pending) {
                    found.push(Found {
                        place: format!("{}:{at}", rel(&f)),
                        args,
                        inline: false,
                    });
                }
                pending.clear();
            }
        }
    }
    found
}

#[test]
fn the_tokenizer_reads_shell_like_a_shell() {
    let cmds = quark_commands(
        "printf '%s' \"$PW\" | quark secret set demo-password   # a comment\n\
         quark dashboard get train -o yaml > train.yaml\n\
         quark job wait train --timeout 2h; echo $?\n\
         QUARK_CONTEXT=staging quark job list --state 'queued' 2>&1\n\
         (umask 077; quark job get j-1 --json)\n\
         curl -H \"Authorization: Bearer $(quark auth token)\" https://quark.example.com\n\
         quark estimate --name x \\\n    --cpu 2 && quark queue",
    );
    let want: Vec<Vec<&str>> = vec![
        vec!["secret", "set", "demo-password"],
        vec!["dashboard", "get", "train", "-o", "yaml"],
        vec!["job", "wait", "train", "--timeout", "2h"],
        vec!["job", "list", "--state", "queued"],
        vec!["job", "get", "j-1", "--json"],
        vec!["estimate", "--name", "x", "--cpu", "2"],
        vec!["queue"],
        vec!["auth", "token"],
    ];
    assert_eq!(cmds, want);
}

/// Commands that build a whole spec from flags refuse one that is missing a part, which the
/// parser cannot see: every part is optional so that `-f` can supply it. This builds the spec
/// with the command's own code and returns what it would refuse the command for.
///
/// A command that reads a file (`-f`, `--env-file`) is left alone: the file is the reader's.
fn spec_refusal(argv: &[String]) -> Option<String> {
    use clap::FromArgMatches;
    use quark_cli::cli::{Cli, Command, JobSub, ServiceSub};

    let matches = quark_cli::cli::command().try_get_matches_from(argv).ok()?;
    let cli = Cli::from_arg_matches(&matches).ok()?;
    let job = |a: &quark_cli::cli::JobSpecArgs| {
        (a.file.is_none() && a.env_file.is_empty())
            .then(|| quark_cli::spec::job_spec(a).err())
            .flatten()
    };
    let refused = match &cli.command {
        Command::Estimate(a) => job(&a.spec),
        Command::Job(j) => match &j.command {
            JobSub::Submit(a) => job(&a.spec),
            _ => None,
        },
        Command::Service(s) => match &s.command {
            ServiceSub::Create(a) if a.spec.file.is_none() && a.spec.env_file.is_empty() => {
                quark_cli::spec::service_spec(&a.spec).err()
            }
            _ => None,
        },
        _ => None,
    }?;
    let mut said: Vec<String> = refused
        .violations
        .iter()
        .map(|v| v.message.clone())
        .collect();
    if said.is_empty() {
        said.push(refused.message.clone());
    }
    Some(said.join(" "))
}

#[test]
fn a_spec_command_is_checked_by_the_code_that_runs_it() {
    let refusal = |s: &str| {
        let mut argv = vec!["quark".to_string()];
        argv.extend(s.split(' ').map(String::from));
        spec_refusal(&argv)
    };
    let said = refusal("estimate --cpu 4 --memory 2Gi").unwrap();
    assert!(said.contains("--name"), "{said}");
    let said = refusal("service create --name demo --port 80").unwrap();
    assert!(
        said.contains("--image") && said.contains("--cpu and --memory"),
        "{said}"
    );
    let said = refusal("job submit --name a --image b").unwrap();
    assert!(said.contains("--cpu and --memory"), "{said}");
    assert_eq!(refusal("estimate -f train.yaml --compare cpu=2"), None);
    assert_eq!(
        refusal("job submit --name a --image b --cpu 1 --memory 1Gi"),
        None
    );
    assert_eq!(
        refusal("service create --name a --image b --port 80 --cpu 1 --memory 1Gi --ttl 1h"),
        None
    );
    assert_eq!(refusal("job list --name a"), None);
}

#[test]
fn every_documented_command_parses() {
    let mut skipped = 0;
    let found = all_commands(&mut skipped);
    // A floor, so a broken extractor cannot pass by finding nothing.
    assert!(
        found.len() > 150,
        "only {} commands found; is the extraction broken?",
        found.len()
    );
    let mut bad = Vec::new();
    for f in &found {
        let mut argv = vec!["quark".to_string()];
        argv.extend(f.args.iter().cloned());
        match quark_cli::cli::command().try_get_matches_from(&argv) {
            Ok(_) => {
                // Inline spans name a command rather than run it.
                if let Some(why) = spec_refusal(&argv).filter(|_| !f.inline) {
                    bad.push(format!(
                        "{}: quark {}\n    parses, but is refused: {why}",
                        f.place,
                        f.args.join(" ")
                    ));
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {}
            Err(e)
                if f.inline
                    && matches!(
                        e.kind(),
                        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                            | ErrorKind::MissingSubcommand
                            | ErrorKind::MissingRequiredArgument
                    ) => {}
            Err(e) => bad.push(format!(
                "{}: quark {}\n    {}",
                f.place,
                f.args.join(" "),
                e.render().to_string().lines().next().unwrap_or_default()
            )),
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {} documented commands do not parse ({} lines skipped as illustrative):\n{}",
        bad.len(),
        found.len(),
        skipped,
        bad.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// Manifests and specs
// ---------------------------------------------------------------------------------------------

fn decode<T: serde::de::DeserializeOwned>(v: Value, what: &str) -> Result<T, String> {
    quark_cli::input::decode(v, what).map_err(|e| e.message.clone())
}

fn under(vs: Vec<Violation>, at: &str) -> Vec<String> {
    vs.into_iter()
        .map(|v| format!("{at}{}: {} ({})", v.field, v.message, v.code))
        .collect()
}

/// Everything the model says is wrong with a manifest, including names it uses that are not in
/// it (the server swaps a manifest's names for ids, so an unknown name is a refusal there).
fn check_manifest(m: &Manifest) -> Vec<String> {
    let mut out = under(m.validate(), "");
    let jobs: Vec<&str> = m.jobs.iter().map(|j| j.name.as_str()).collect();
    let services: Vec<&str> = m.services.iter().map(|s| s.name.as_str()).collect();
    for (i, j) in m.jobs.iter().enumerate() {
        out.extend(under(j.validate(), &format!("jobs[{i}].")));
        for a in &j.after {
            if !jobs.contains(&a.as_str()) {
                out.push(format!("jobs[{i}].after: {a} is not a job of the manifest"));
            }
        }
        if j.pipeline.is_some() {
            out.push(format!(
                "jobs[{i}].pipeline: set by apply, not in a manifest"
            ));
        }
    }
    for (i, s) in m.services.iter().enumerate() {
        out.extend(under(s.validate(), &format!("services[{i}].")));
    }
    for (i, d) in m.dashboards.iter().enumerate() {
        out.extend(under(d.validate(), &format!("dashboards[{i}].")));
        if let Some(j) = &d.target.job
            && !jobs.contains(&j.as_str())
        {
            out.push(format!(
                "dashboards[{i}].target.job: {j} is not a job of the manifest"
            ));
        }
        if let Some(s) = &d.target.service
            && !services.contains(&s.as_str())
        {
            out.push(format!(
                "dashboards[{i}].target.service: {s} is not a service of the manifest"
            ));
        }
        if let (Some(p), Some(mp)) = (&d.target.pipeline, &m.pipeline)
            && p != mp
        {
            out.push(format!(
                "dashboards[{i}].target.pipeline: {p} is not this manifest's pipeline {mp}"
            ));
        }
    }
    for (i, c) in m.controls.iter().enumerate() {
        out.extend(under(c.validate(), &format!("controls[{i}].")));
        for j in &c.jobs {
            if !jobs.contains(&j.as_str()) {
                out.push(format!(
                    "controls[{i}].jobs: {j} is not a job of the manifest"
                ));
            }
        }
        for s in &c.services {
            if !services.contains(&s.as_str()) {
                out.push(format!(
                    "controls[{i}].services: {s} is not a service of the manifest"
                ));
            }
        }
    }
    out
}

const MANIFEST_KEYS: &[&str] = &["pipeline", "jobs", "services", "dashboards", "controls"];

/// Decodes a YAML or JSON document as whatever it is, and validates it.
fn check_document(text: &str, what: &str) -> Result<&'static str, Vec<String>> {
    let v = quark_cli::input::parse_document(text, what).map_err(|e| vec![e.message.clone()])?;
    let keys: Vec<String> = v
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let has = |k: &str| keys.iter().any(|x| x == k);
    if !keys.is_empty() && keys.iter().all(|k| MANIFEST_KEYS.contains(&k.as_str())) {
        let m: Manifest = decode(v, what).map_err(|e| vec![e])?;
        let problems = check_manifest(&m);
        return if problems.is_empty() {
            Ok("manifest")
        } else {
            Err(problems)
        };
    }
    if has("port") {
        let s: ServiceSpec = decode(v, what).map_err(|e| vec![e])?;
        let p = under(s.validate(), "");
        return if p.is_empty() { Ok("service") } else { Err(p) };
    }
    if has("charts") {
        let d: DashboardSpec = decode(v, what).map_err(|e| vec![e])?;
        let p = under(d.validate(), "");
        return if p.is_empty() {
            Ok("dashboard")
        } else {
            Err(p)
        };
    }
    if has("actions") || (has("jobs") || has("services")) && has("expose") {
        let c: ControlSpec = decode(v, what).map_err(|e| vec![e])?;
        let p = under(c.validate(), "");
        return if p.is_empty() { Ok("control") } else { Err(p) };
    }
    if has("resources") {
        let j: JobSpec = decode(v, what).map_err(|e| vec![e])?;
        let p = under(j.validate(), "");
        return if p.is_empty() { Ok("job") } else { Err(p) };
    }
    Err(vec![
        "not a manifest, job, service, dashboard or control; fence a partial spec as ```yaml fragment"
            .into(),
    ])
}

fn spec_files() -> Vec<PathBuf> {
    let yaml = |p: &Path| ext(p, &["yaml", "yml", "json"]);
    let mut all = files("examples", &yaml);
    all.extend(files("skills", &yaml));
    all
}

#[test]
fn every_example_manifest_and_spec_is_valid() {
    let all = spec_files();
    assert!(all.len() >= 5, "found only {all:?}");
    let mut bad = Vec::new();
    for f in &all {
        let text = std::fs::read_to_string(f).unwrap();
        if let Err(problems) = check_document(&text, &rel(f)) {
            bad.push(format!("{}:\n    {}", rel(f), problems.join("\n    ")));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn every_yaml_block_in_the_docs_is_valid() {
    let mut bad = Vec::new();
    let mut checked = 0;
    for f in markdown() {
        let text = std::fs::read_to_string(&f).unwrap();
        for (info, line, body) in fences(&text) {
            let mut words = info.split_whitespace();
            if !matches!(words.next(), Some("yaml" | "yml" | "json")) {
                continue;
            }
            if words.any(|w| w == "fragment") {
                continue;
            }
            checked += 1;
            if let Err(p) = check_document(&body, &format!("{}:{line}", rel(&f))) {
                bad.push(format!(
                    "{} (block at line {line}):\n    {}",
                    rel(&f),
                    p.join("\n    ")
                ));
            }
        }
    }
    assert!(checked >= 3, "only {checked} YAML blocks checked");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn the_checks_catch_broken_manifests() {
    let broken = "pipeline: x\njobs:\n  - name: train\n    image: ada/train:1\n    resources: {cpu: \"1\", memory: 1Gi}\n    after: [prepare]\ncontrols:\n  - name: c\n    jobs: [train]\n    expose: {access: {mode: open}}\n";
    let problems = check_document(broken, "broken").unwrap_err();
    assert!(problems.iter().any(|p| p.contains("after")), "{problems:?}");
    assert!(
        problems.iter().any(|p| p.contains("open_control")),
        "{problems:?}"
    );
    let typo = "pipeline: x\njobs:\n  - name: train\n    image: ada/train:1\n    resource: {cpu: \"1\", memory: 1Gi}\n";
    assert!(check_document(typo, "typo").is_err());
    let unknown = "replicas: 2\n";
    assert!(check_document(unknown, "unknown").is_err());
}

#[test]
fn the_example_shipped_in_the_pipelines_skill_is_the_example() {
    let skill = root().join("skills/quark-pipelines/example");
    let example = root().join("examples/training-pipeline");
    let mut names: Vec<String> = std::fs::read_dir(&skill)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.') && n != "__pycache__")
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["Dockerfile", "pipeline.yaml", "quarkmetrics.py", "train.py"]
    );
    for n in names {
        let a = std::fs::read(skill.join(&n)).unwrap();
        let b = std::fs::read(example.join(&n)).unwrap();
        assert!(
            a == b,
            "skills/quark-pipelines/example/{n} differs from examples/training-pipeline/{n}; copy the example over"
        );
    }
}

/// Every file under `dir`, by its path from there.
fn contents(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(at: &Path, top: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in std::fs::read_dir(at).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, top, out);
            } else {
                let name = p.strip_prefix(top).unwrap().to_path_buf();
                out.insert(name, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// One stage of the training example, as its container would run it: the image's entry point
/// with the spec's arguments and environment, and `volume` where the spec mounts `/data`.
fn stage(args: &[String], env: &BTreeMap<String, String>, volume: &Path) -> Command {
    let example = root().join("examples/training-pipeline");
    let mut c = Command::new("python3");
    c.arg(example.join("train.py"))
        .args(args)
        .current_dir(&example)
        .envs(env)
        // Small enough to finish in a second or two; what each stage reads and writes is the
        // same at any size. Nothing is pushed: outside Quark there is no address to push to.
        .env("DATA_DIR", volume)
        .env("SAMPLES", "400")
        .env("STEPS", "40")
        .env("BATCH", "64")
        .env("CHECKPOINT_EVERY", "10")
        .env("PROCS", "1")
        .env("MIN_ACCURACY", "0")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env_remove("QUARK_METRICS_URL")
        .env_remove("QUARK_METRICS_TOKEN")
        .env_remove("CHECKPOINT_DIR");
    c
}

/// `GET path` from a server on this machine: the status line's code and the body.
fn get_local(port: u16, path: &str) -> std::io::Result<(u16, String)> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut answer = String::new();
    s.read_to_string(&mut answer)?;
    let code = answer
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = answer.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    Ok((code, body.to_string()))
}

/// The example is run the way its manifest runs it. On a cluster a write to a volume mounted
/// read-only fails the stage; here the same write is seen as a change to the directory. The
/// example's evaluation once wrote its report to a volume its manifest mounted read-only, which
/// every other check let through and a real cluster did not.
#[test]
fn the_training_example_runs_with_the_mounts_its_manifest_gives_it() {
    if Command::new("python3").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("CI").is_none(),
            "python3 is needed to run the training example"
        );
        eprintln!("skipped: python3 is not installed");
        return;
    }
    let text =
        std::fs::read_to_string(root().join("examples/training-pipeline/pipeline.yaml")).unwrap();
    let manifest: Manifest = serde_yaml::from_str(&text).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let volume = dir.path();
    let mounts = |volumes: &[quark_model::VolumeMount], what: &str| {
        let [mount] = volumes else {
            panic!("{what} mounts {} volumes, not the one", volumes.len());
        };
        assert_eq!(mount.path, "/data", "{what}");
        mount.read_only
    };

    assert_eq!(
        manifest.jobs.iter().map(|j| &j.name).collect::<Vec<_>>(),
        ["prepare", "train", "evaluate"]
    );
    for job in &manifest.jobs {
        let read_only = mounts(&job.volumes, &job.name);
        let before = contents(volume);
        let out = stage(&job.args, &job.env, volume).output().unwrap();
        assert!(
            out.status.success(),
            "{} failed:\n{}{}",
            job.name,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if read_only {
            assert!(
                contents(volume) == before,
                "{} mounts its volume read-only and wrote to it; on a cluster that write fails",
                job.name
            );
        }
    }
    // Training again on the same volume, as a second apply or a retry of the stage does: the
    // checkpoint is already at the last step, and the run says so with the numbers it holds.
    let train = &manifest.jobs[1];
    let out = stage(&train.args, &train.env, volume).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("nothing left to train") && !text.contains("nan"),
        "{text}"
    );
    let written = contents(volume);
    for file in ["dataset.json", "checkpoints/latest.json", "eval.json"] {
        assert!(
            written.contains_key(Path::new(file)),
            "no {file} among {:?}",
            written.keys().collect::<Vec<_>>()
        );
    }

    // The status page, which reads what the stages wrote.
    let [service] = &manifest.services[..] else {
        panic!("the example has one service");
    };
    assert!(mounts(&service.volumes, &service.name));
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert_eq!(service.port, 8080);
    let mut page = stage(&service.args, &service.env, volume)
        .env("PORT", port.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let health = service.health.as_ref().map(|h| h.path.as_str()).unwrap();
    let asked = (|| {
        let until = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            match get_local(port, health) {
                Ok((200, _)) => break,
                _ if std::time::Instant::now() > until => return Err("it never became ready"),
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        let (code, status) = get_local(port, "/status.json").map_err(|_| "no status")?;
        let (page_code, _) = get_local(port, "/").map_err(|_| "no page")?;
        let metrics = service.metrics.as_ref().map(|m| m.path.clone()).unwrap();
        let (metrics_code, _) = get_local(port, &metrics).map_err(|_| "no metrics")?;
        Ok((code, status, page_code, metrics_code))
    })();
    page.kill().unwrap();
    page.wait().unwrap();
    let (code, status, page_code, metrics_code) = asked.unwrap();
    assert_eq!((code, page_code, metrics_code), (200, 200, 200));
    let status: Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["training"]["step"], 40, "{status}");
    assert!(status["evaluation"]["accuracy"].is_number(), "{status}");
    assert!(
        contents(volume) == written,
        "the status page mounts its volume read-only and wrote to it"
    );
}

#[test]
fn every_skill_has_a_name_and_a_description() {
    let dirs: Vec<PathBuf> = std::fs::read_dir(root().join("skills"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    assert!(dirs.len() >= 7, "{dirs:?}");
    for d in dirs {
        let name = d.file_name().unwrap().to_string_lossy().to_string();
        let text = std::fs::read_to_string(d.join("SKILL.md"))
            .unwrap_or_else(|_| panic!("skills/{name} has no SKILL.md"));
        let front = text
            .strip_prefix("---\n")
            .and_then(|t| t.split_once("\n---\n"))
            .map(|(f, _)| f)
            .unwrap_or_else(|| panic!("skills/{name}/SKILL.md has no front matter"));
        let v: serde_yaml::Value = serde_yaml::from_str(front).unwrap();
        assert_eq!(
            v["name"].as_str(),
            Some(name.as_str()),
            "skills/{name}: name"
        );
        let desc = v["description"].as_str().unwrap_or_default();
        assert!(
            desc.len() > 80 && desc.len() <= 1024,
            "skills/{name}: the description says when to use it, in at most 1024 characters"
        );
        // Every file a skill points to by name exists.
        for (n, line) in text.lines().enumerate() {
            for part in line.split('`') {
                if let Some(file) = part.strip_prefix("quark skills show ") {
                    let mut w = file.split_whitespace();
                    let (skill, path) = (w.next().unwrap_or(""), w.next());
                    let target = match path {
                        Some(p) => root().join("skills").join(skill).join(p),
                        None => root().join("skills").join(skill).join("SKILL.md"),
                    };
                    assert!(
                        target.is_file(),
                        "skills/{name}/SKILL.md:{} points to {} which does not exist",
                        n + 1,
                        target.display()
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The command's own reading of the example files
// ---------------------------------------------------------------------------------------------

fn window() -> Value {
    json!({"kind": "week", "start": "2026-12-14T00:00:00Z", "end": "2026-12-21T00:00:00Z",
           "used": 1.0, "reserved": 0.0, "limit": 500.0, "remaining": 499.0})
}

fn estimate() -> Value {
    json!({"rate": 1.0, "max_cost": 1.0, "max_runtime": 3600, "schedulable": true,
           "fits_now": true, "queue_ahead": 0, "week": window(), "month": window(),
           "within_limits": true})
}

#[test]
fn the_command_dry_runs_every_example_file() {
    let fake = Fake::start();
    fake.on(
        "POST",
        "/apply",
        vec![Reply::ok(
            json!({"jobs": [], "services": [], "max_cost": 2.5,
                               "service_rate": 0.25, "ok": true}),
        )],
    );
    fake.on("POST", "/services", vec![Reply::ok(estimate())]);
    let q = Quark::new(&fake);
    let mut ran = 0;
    for f in spec_files() {
        let text = std::fs::read_to_string(&f).unwrap();
        let kind = check_document(&text, &rel(&f)).unwrap_or("invalid");
        let path = f.to_string_lossy().to_string();
        let args: Vec<&str> = match kind {
            "manifest" => vec!["apply", "-f", &path, "--dry-run", "--json"],
            "service" => vec!["service", "create", "-f", &path, "--dry-run", "--json"],
            _ => continue,
        };
        let r = q.run(&args);
        assert_eq!(
            r.code,
            0,
            "quark {}: {}{}",
            args.join(" "),
            r.stdout,
            r.stderr
        );
        ran += 1;
    }
    assert!(ran >= 5, "dry-ran only {ran} files");
    // What the command sent is the file, decoded by the model's own types.
    let applied = fake.requests("POST", "/apply");
    assert!(
        applied
            .iter()
            .all(|s| s.param("dry_run").as_deref() == Some("true"))
    );
    let sent: Vec<Manifest> = applied
        .iter()
        .map(|s| serde_json::from_value(s.json()).unwrap())
        .collect();
    assert!(sent.iter().any(|m| {
        m.pipeline.as_deref() == Some("moons")
            && m.jobs
                .iter()
                .any(|j| j.name == "train" && j.priority == quark_model::Priority::High)
    }));
}
