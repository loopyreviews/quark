//! What the command prints and how.
//!
//! Two audiences share one command. On a terminal the default is a readable table; anywhere else,
//! or with `--json` / `-o json`, stdout carries exactly the API's JSON and nothing else. Progress,
//! notes and prompts go to stderr, and only when a person is there to see them.

use std::io::{IsTerminal, Write};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::error::{CliError, Result};

/// The output format of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    /// Aligned columns for people. The default on a terminal.
    Table,
    /// The API's JSON, unchanged. The default when stdout is not a terminal.
    Json,
    /// The same document as YAML.
    Yaml,
    /// Ids (or names) only, one per line.
    Name,
}

/// Where output goes and how it looks. Built once per invocation.
#[derive(Clone, Debug)]
pub struct Output {
    pub format: Format,
    /// Colour is used on stdout and stderr.
    pub color: bool,
    pub stdout_tty: bool,
    pub stderr_tty: bool,
    pub stdin_tty: bool,
}

impl Output {
    /// Decides the format and colour from the flags and the environment.
    pub fn detect(explicit: Option<Format>, json: bool, no_color: bool) -> Output {
        let stdout_tty = std::io::stdout().is_terminal();
        let stderr_tty = std::io::stderr().is_terminal();
        let stdin_tty = std::io::stdin().is_terminal();
        let format = if json {
            Format::Json
        } else {
            explicit.unwrap_or(if stdout_tty {
                Format::Table
            } else {
                Format::Json
            })
        };
        let env_no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let color = !no_color && !env_no_color && stdout_tty && format == Format::Table;
        Output {
            format,
            color,
            stdout_tty,
            stderr_tty,
            stdin_tty,
        }
    }

    /// Errors are JSON unless the output is a table for a person.
    pub fn json_errors(&self) -> bool {
        self.format != Format::Table
    }

    /// A person can answer a question: stdin and stderr are both terminals.
    pub fn interactive(&self) -> bool {
        self.stdin_tty && self.stderr_tty
    }

    /// Progress and other chatter on stderr is welcome.
    pub fn chatty(&self) -> bool {
        self.stderr_tty
    }

    /// Prints a value the API returned. Tables come from `table`; the machine formats print the
    /// value as it came. If the value does not have the expected shape for a table, it is printed
    /// as JSON with a note rather than dropped.
    pub fn emit(&self, value: &Value, table: impl FnOnce(&Value) -> Result<String>) -> Result<()> {
        match self.format {
            Format::Json => print_stdout(&format!("{}\n", to_json(value))),
            Format::Yaml => print_stdout(&to_yaml(value)),
            Format::Name => {
                let mut s = String::new();
                for name in names_of(value) {
                    s.push_str(&name);
                    s.push('\n');
                }
                print_stdout(&s)
            }
            Format::Table => match table(value) {
                Ok(text) => print_stdout(&text),
                Err(e) => {
                    self.note(&format!(
                        "Could not show this as a table ({}); here is the JSON.",
                        e.message
                    ));
                    print_stdout(&format!("{}\n", to_json_pretty(value)))
                }
            },
        }
    }

    /// Like [`Output::emit`] for something the command built itself (not an API response).
    pub fn emit_serialize<T: Serialize>(
        &self,
        value: &T,
        table: impl FnOnce(&Value) -> Result<String>,
    ) -> Result<()> {
        let v = serde_json::to_value(value)
            .map_err(|e| CliError::local(format!("Could not encode the output: {e}.")))?;
        self.emit(&v, table)
    }

    /// A line for people on stderr. Printed on a terminal only.
    pub fn note(&self, msg: &str) {
        if self.stderr_tty {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "{msg}");
        }
    }

    /// A line on stderr whatever is attached: things a caller must know, like a warning.
    pub fn warn(&self, msg: &str) {
        let mut err = std::io::stderr().lock();
        if self.stderr_tty && self.color {
            let _ = writeln!(err, "\x1b[33mwarning:\x1b[0m {msg}");
        } else {
            let _ = writeln!(err, "warning: {msg}");
        }
    }

    /// A status line on stderr: for people it is plain text; for programs too, since stderr is
    /// not part of the output contract. Used for state changes during waits.
    pub fn status(&self, msg: &str) {
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{msg}");
    }

    /// Wraps `text` in an ANSI style when colour is on.
    pub fn paint(&self, style: Style, text: &str) -> String {
        paint(self.color, style, text)
    }
}

/// Writes to stdout, treating a closed pipe (`quark job list | head`) as success.
pub fn print_stdout(s: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    match out.write_all(s.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(CliError::local(format!("Could not write to stdout: {e}."))),
    }
}

/// Compact JSON on one line.
pub fn to_json(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

pub fn to_json_pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

pub fn to_yaml(v: &Value) -> String {
    serde_yaml::to_string(v).unwrap_or_default()
}

/// The ids or names in a value: the items of a page or array, or the object itself. Each item
/// gives its `id`, else `name`, else `username`, else `node`, else `reference`.
pub fn names_of(v: &Value) -> Vec<String> {
    let items: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => match o.get("items") {
            Some(Value::Array(a)) => a.iter().collect(),
            _ => vec![v],
        },
        _ => vec![v],
    };
    items
        .into_iter()
        .filter_map(|item| {
            for key in ["id", "name", "username", "node", "reference", "url"] {
                if let Some(Value::String(s)) = item.get(key) {
                    return Some(s.clone());
                }
            }
            match item {
                Value::String(s) => Some(s.clone()),
                _ => None,
            }
        })
        .collect()
}

/// Parses an API value into a model type for rendering.
pub fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T> {
    serde_json::from_value(v.clone()).map_err(|e| CliError::local(format!("unexpected shape: {e}")))
}

// ---------------------------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Dim,
    Green,
    Red,
    Yellow,
    Cyan,
}

pub fn paint(on: bool, style: Style, text: &str) -> String {
    if !on || text.is_empty() {
        return text.to_string();
    }
    let code = match style {
        Style::Bold => "1",
        Style::Dim => "2",
        Style::Green => "32",
        Style::Red => "31",
        Style::Yellow => "33",
        Style::Cyan => "36",
    };
    format!("\x1b[{code}m{text}\x1b[0m")
}

/// The colour of a state word: green for good, red for bad, yellow for waiting.
pub fn state_style(state: &str) -> Option<Style> {
    match state {
        "running" | "succeeded" | "ready" | "ok" | "active" | "current" | "installed"
        | "updated" => Some(Style::Green),
        "failed" | "timed_out" | "error" | "fail" | "disabled" | "denied" => Some(Style::Red),
        "queued" | "starting" | "deploying" | "degraded" | "pending" | "suspended" | "warn"
        | "kept" | "outdated" => Some(Style::Yellow),
        "cancelled" | "stopped" | "expired" => Some(Style::Dim),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------------------------

/// A table of aligned columns. Cells may carry ANSI colour; widths ignore it.
pub struct Table {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    color: bool,
}

impl Table {
    pub fn new(color: bool, headers: &[&str]) -> Table {
        Table {
            headers: headers.iter().map(|h| h.to_string()).collect(),
            rows: Vec::new(),
            color,
        }
    }

    pub fn row(&mut self, cells: Vec<String>) {
        self.rows.push(cells);
    }

    /// A cell coloured by its state word.
    pub fn state(&self, state: &str) -> String {
        match state_style(state) {
            Some(s) => paint(self.color, s, state),
            None => state.to_string(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn render(&self) -> String {
        let cols = self.headers.len();
        let mut widths: Vec<usize> = self.headers.iter().map(|h| visible_len(h)).collect();
        for row in &self.rows {
            for (i, cell) in row.iter().enumerate().take(cols) {
                widths[i] = widths[i].max(visible_len(cell));
            }
        }
        let mut out = String::new();
        let header: Vec<String> = self
            .headers
            .iter()
            .map(|h| paint(self.color, Style::Bold, h))
            .collect();
        push_row(&mut out, &header, &widths);
        for row in &self.rows {
            push_row(&mut out, row, &widths);
        }
        out
    }
}

fn push_row(out: &mut String, cells: &[String], widths: &[usize]) {
    let mut line = String::new();
    for (i, w) in widths.iter().enumerate() {
        let cell = cells.get(i).map(String::as_str).unwrap_or("");
        line.push_str(cell);
        if i + 1 < widths.len() {
            let pad = w.saturating_sub(visible_len(cell)) + 3;
            line.push_str(&" ".repeat(pad));
        }
    }
    out.push_str(line.trim_end());
    out.push('\n');
}

/// Characters a person sees: ANSI escapes do not count.
pub fn visible_len(s: &str) -> usize {
    let mut n = 0;
    let mut in_escape = false;
    for c in s.chars() {
        if in_escape {
            if c.is_ascii_alphabetic() {
                in_escape = false;
            }
        } else if c == '\x1b' {
            in_escape = true;
        } else {
            n += 1;
        }
    }
    n
}

/// Key and value lines for one object, keys aligned.
pub struct Details {
    rows: Vec<(String, String)>,
    color: bool,
}

impl Details {
    pub fn new(color: bool) -> Details {
        Details {
            rows: Vec::new(),
            color,
        }
    }

    pub fn add(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.rows.push((key.to_string(), value));
        }
    }

    pub fn opt(&mut self, key: &str, value: Option<impl Into<String>>) {
        if let Some(v) = value {
            self.add(key, v);
        }
    }

    pub fn render(&self) -> String {
        let w = self.rows.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
        let mut out = String::new();
        for (k, v) in &self.rows {
            let key = format!("{k}:");
            let pad = " ".repeat(w + 2 - key.len().min(w + 1));
            let key = paint(self.color, Style::Bold, &key);
            let mut lines = v.lines();
            out.push_str(&format!("{key}{pad}{}\n", lines.next().unwrap_or("")));
            for more in lines {
                out.push_str(&format!("{}{more}\n", " ".repeat(w + 2)));
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Times, sizes and units
// ---------------------------------------------------------------------------------------------

/// "3m ago", "in 2h", "just now".
pub fn relative(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - at).num_seconds();
    let (n, future) = if secs < 0 {
        (-secs, true)
    } else {
        (secs, false)
    };
    if n < 5 {
        return "just now".into();
    }
    let span = short_duration(n as u64);
    if future {
        format!("in {span}")
    } else {
        format!("{span} ago")
    }
}

/// The largest one or two units of a duration: `45s`, `12m`, `3h20m`, `2d4h`.
pub fn short_duration(secs: u64) -> String {
    let (d, h, m, s) = (
        secs / 86_400,
        secs % 86_400 / 3600,
        secs % 3600 / 60,
        secs % 60,
    );
    if d > 0 {
        if h > 0 {
            format!("{d}d{h}h")
        } else {
            format!("{d}d")
        }
    } else if h > 0 {
        if m > 0 {
            format!("{h}h{m}m")
        } else {
            format!("{h}h")
        }
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

pub fn ago(at: Option<DateTime<Utc>>) -> String {
    at.map(|t| relative(t, Utc::now())).unwrap_or_default()
}

pub fn time_and_ago(at: DateTime<Utc>) -> String {
    format!(
        "{} ({})",
        at.format("%Y-%m-%d %H:%M:%S UTC"),
        relative(at, Utc::now())
    )
}

/// Bytes in binary units: `512 B`, `3.4 MiB`, `1.2 GiB`.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// A compute-unit amount with its unit.
pub fn cu(v: quark_model::Cu) -> String {
    format!("{v} CU")
}

pub fn cu_rate(v: quark_model::Cu) -> String {
    format!("{v} CU/h")
}

pub fn window(w: &quark_model::WindowUsage) -> String {
    let used = w.used + w.reserved;
    match (w.limit, w.remaining) {
        (Some(limit), Some(rem)) => format!(
            "{} used + {} reserved of {} ({} left)",
            w.used, w.reserved, limit, rem
        ),
        _ => format!(
            "{} used + {} reserved = {} (no limit)",
            w.used, w.reserved, used
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn tables_align_and_ignore_colour() {
        let mut t = Table::new(false, &["ID", "STATE"]);
        t.row(vec!["j-1".into(), "\x1b[32mrunning\x1b[0m".into()]);
        t.row(vec!["j-200000".into(), "queued".into()]);
        let text = t.render();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "ID         STATE");
        assert_eq!(lines[2], "j-200000   queued");
        assert_eq!(visible_len("\x1b[32mrunning\x1b[0m"), 7);
    }

    #[test]
    fn relative_times() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();
        assert_eq!(
            relative(now - chrono::Duration::seconds(2), now),
            "just now"
        );
        assert_eq!(relative(now - chrono::Duration::minutes(3), now), "3m ago");
        assert_eq!(
            relative(now + chrono::Duration::minutes(125), now),
            "in 2h5m"
        );
        assert_eq!(relative(now - chrono::Duration::days(3), now), "3d ago");
    }

    #[test]
    fn names_come_from_ids_then_names() {
        let v = serde_json::json!({"items": [{"id": "j-1", "name": "a"}, {"name": "b"}]});
        assert_eq!(names_of(&v), vec!["j-1", "b"]);
        assert_eq!(
            names_of(&serde_json::json!([{"username": "ada"}])),
            vec!["ada"]
        );
        assert_eq!(names_of(&serde_json::json!({"id": "s-1"})), vec!["s-1"]);
    }

    #[test]
    fn sizes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(3 * 1024 * 1024 + 400 * 1024), "3.4 MiB");
    }
}
