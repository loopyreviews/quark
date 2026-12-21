//! Reading what the caller gives: files, stdin, secrets, and answers to questions.
//!
//! Secrets are read from stdin, a file or an environment variable, never from the command
//! line, where every process on the machine can see them. Questions are asked only when a
//! person is at a terminal; otherwise a missing answer is a usage error that names the flag.

use std::io::{BufRead, Read, Write};
use std::path::Path;

use serde_json::Value;

use crate::error::{CliError, Result, io_error};
use crate::output::Output;

/// Reads a file, or stdin for `-`.
pub fn read_source(source: &str) -> Result<String> {
    if source == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| CliError::local(format!("Could not read stdin: {e}.")))?;
        Ok(s)
    } else {
        std::fs::read_to_string(source).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CliError::usage(format!("There is no file {source}."))
            } else {
                io_error("read", Path::new(source), e)
            }
        })
    }
}

/// Parses YAML or JSON (YAML is a superset) into a JSON value. `what` names the input in errors.
pub fn parse_document(text: &str, what: &str) -> Result<Value> {
    if text.trim().is_empty() {
        return Err(CliError::usage(format!("{what} is empty.")));
    }
    let yaml: serde_yaml::Value = serde_yaml::from_str(text)
        .map_err(|e| CliError::usage(format!("{what} is not valid YAML or JSON: {e}.")))?;
    serde_json::to_value(yaml)
        .map_err(|e| CliError::usage(format!("{what} cannot be read as JSON: {e}.")))
}

/// Reads and parses a spec file.
pub fn read_document(source: &str) -> Result<Value> {
    let what = if source == "-" {
        "The spec on stdin".to_string()
    } else {
        format!("The file {source}")
    };
    let text = read_source(source)?;
    parse_document(&text, &what)
}

/// Decodes a document into a model type, turning serde's message into a usage error that names
/// the field.
pub fn decode<T: serde::de::DeserializeOwned>(v: Value, what: &str) -> Result<T> {
    serde_json::from_value(v).map_err(|e| {
        CliError::usage(format!("{what} is not valid: {e}."))
            .hint("Field names and types are in quark explain; specs refuse unknown fields.")
    })
}

/// Reads a secret value from stdin. Refuses a terminal unless a person may type it; typed at a
/// terminal the input is not hidden (the prompt says so), so prefer a pipe or a file. The value is
/// never printed back.
pub fn read_secret_stdin(out: &Output, what: &str, keep_newline: bool) -> Result<String> {
    if out.stdin_tty {
        if !out.stderr_tty {
            return Err(CliError::usage(format!("Give the {what} on stdin.")));
        }
        eprint!("{what} (input is not hidden; end with Enter): ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| CliError::local(format!("Could not read the {what}: {e}.")))?;
        return Ok(line.trim_end_matches(['\n', '\r']).to_string());
    }
    let mut s = String::new();
    std::io::stdin()
        .read_to_string(&mut s)
        .map_err(|e| CliError::local(format!("Could not read the {what} from stdin: {e}.")))?;
    Ok(if keep_newline { s } else { trim_newline(s) })
}

/// Drops one trailing newline (`\n` or `\r\n`), which `echo` and editors add.
pub fn trim_newline(mut s: String) -> String {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    s
}

/// Reads a secret from a file or a named environment variable.
pub fn read_secret_from(
    file: Option<&Path>,
    env: Option<&str>,
    keep_newline: bool,
) -> Result<Option<String>> {
    if let Some(path) = file {
        let s = std::fs::read_to_string(path).map_err(|e| io_error("read", path, e))?;
        return Ok(Some(if keep_newline { s } else { trim_newline(s) }));
    }
    if let Some(var) = env {
        return match std::env::var(var) {
            Ok(v) if !v.is_empty() => Ok(Some(v)),
            _ => Err(CliError::usage(format!(
                "The environment variable {var} is not set or empty."
            ))),
        };
    }
    Ok(None)
}

/// Asks before a destructive action. `--yes` skips the question; without a terminal the
/// question cannot be asked, so it is a usage error naming `--yes`.
pub fn confirm(out: &Output, yes: bool, question: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    if !out.interactive() {
        return Err(CliError::usage(format!(
            "{question} Pass --yes to confirm; no one is at a terminal to ask."
        )));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| CliError::local(format!("Could not read the answer: {e}.")))?;
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => Err(CliError::client(
            "aborted",
            quark_model::exit::FAILED,
            "Nothing was changed.",
        )),
    }
}

/// Splits `KEY=VALUE`. `flag` names the flag in the error.
pub fn key_value(raw: &str, flag: &str) -> Result<(String, String)> {
    match raw.split_once('=') {
        Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_string(), v.to_string())),
        _ => Err(CliError::usage(format!(
            "{flag} takes KEY=VALUE; \"{raw}\" has no key."
        ))),
    }
}

/// Reads `KEY=VALUE` lines from an env file: blank lines and `#` comments are skipped, an
/// `export ` prefix is allowed, and matching quotes around the value are removed.
pub fn read_env_file(path: &Path) -> Result<Vec<(String, String)>> {
    let text = std::fs::read_to_string(path).map_err(|e| io_error("read", path, e))?;
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            return Err(CliError::usage(format!(
                "Line {} of {} is not KEY=VALUE.",
                i + 1,
                path.display()
            )));
        };
        let v = v.trim();
        let v = if v.len() >= 2
            && ((v.starts_with('"') && v.ends_with('"'))
                || (v.starts_with('\'') && v.ends_with('\'')))
        {
            &v[1..v.len() - 1]
        } else {
            v
        };
        out.push((k.trim().to_string(), v.to_string()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_read_as_yaml_or_json() {
        let v = parse_document("name: a\nresources: {cpu: 2}\n", "x").unwrap();
        assert_eq!(v["resources"]["cpu"], 2);
        let v = parse_document(r#"{"name":"a"}"#, "x").unwrap();
        assert_eq!(v["name"], "a");
        assert!(parse_document("  ", "x").is_err());
        assert!(parse_document("a: [", "x").is_err());
    }

    #[test]
    fn env_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(".env");
        std::fs::write(&p, "# c\nA=1\nexport B=\"two words\"\n\nC='x=y'\n").unwrap();
        let kv = read_env_file(&p).unwrap();
        assert_eq!(
            kv,
            vec![
                ("A".into(), "1".into()),
                ("B".into(), "two words".into()),
                ("C".into(), "x=y".into())
            ]
        );
        std::fs::write(&p, "oops\n").unwrap();
        assert!(read_env_file(&p).is_err());
    }

    #[test]
    fn newlines_trim_once() {
        assert_eq!(trim_newline("a\n".into()), "a");
        assert_eq!(trim_newline("a\r\n".into()), "a");
        assert_eq!(trim_newline("a\n\n".into()), "a\n");
    }
}
