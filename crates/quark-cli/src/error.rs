//! Errors of the command, in the API's error shape.
//!
//! Every failure, whether the server sent it or the command found it before sending anything,
//! is a [`CliError`]: a stable code, a sentence, an optional hint, violations pinned to fields,
//! and the exit status. With JSON output it is printed as `{"error": {...}}`, exactly like the
//! API's error body, so a caller parses one shape whatever went wrong.
//!
//! The codes are the API's [`ErrorCode`]s plus a few that only the client can produce:
//!
//! | code | exit | when |
//! |---|---|---|
//! | `workload_failed` | 1 | a job or pipeline that `wait` watched ended badly |
//! | `timeout` | 9 | a `wait` reached its deadline |
//! | `interrupted` | 130 | Ctrl-C during a wait or a stream |
//! | `outcome_unknown` | 4 | a write was sent but no answer came back |

use quark_model::{ApiError, ErrorCode, Violation, exit};
use serde::Serialize;

/// The client-only error codes. See the module documentation.
pub mod code {
    pub const WORKLOAD_FAILED: &str = "workload_failed";
    pub const TIMEOUT: &str = "timeout";
    pub const INTERRUPTED: &str = "interrupted";
    pub const OUTCOME_UNKNOWN: &str = "outcome_unknown";
}

/// A failure of the command, ready to print and exit with.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CliError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<Violation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The process exit status this error ends the command with.
    #[serde(skip)]
    pub exit: i32,
}

/// The body printed on stderr with JSON output: `{"error": {...}}`.
#[derive(Serialize)]
pub struct CliErrorBody<'a> {
    pub error: &'a CliError,
}

pub type Result<T, E = CliError> = std::result::Result<T, E>;

impl CliError {
    /// An error with one of the API's codes; the exit status follows the code.
    pub fn api(code: ErrorCode, message: impl Into<String>) -> CliError {
        CliError {
            code: code.as_str().to_string(),
            message: message.into(),
            hint: None,
            retryable: code.retryable(),
            violations: Vec::new(),
            request_id: None,
            exit: code.exit_code(),
        }
    }

    /// An error with a client-only code and an explicit exit status.
    pub fn client(code: &str, exit: i32, message: impl Into<String>) -> CliError {
        CliError {
            code: code.to_string(),
            message: message.into(),
            hint: None,
            retryable: false,
            violations: Vec::new(),
            request_id: None,
            exit,
        }
    }

    /// The command line or a local input is wrong. Exit 2.
    pub fn usage(message: impl Into<String>) -> CliError {
        CliError::api(ErrorCode::InvalidRequest, message)
    }

    /// A local input failed validation; each violation names its field. Exit 2.
    pub fn validation(violations: Vec<Violation>) -> CliError {
        let e = ApiError::validation(violations);
        CliError::from(e)
    }

    pub fn not_found(message: impl Into<String>) -> CliError {
        CliError::api(ErrorCode::NotFound, message)
    }

    pub fn unavailable(message: impl Into<String>) -> CliError {
        CliError::api(ErrorCode::Unavailable, message)
    }

    pub fn unauthenticated(message: impl Into<String>) -> CliError {
        CliError::api(ErrorCode::Unauthenticated, message)
    }

    pub fn conflict(message: impl Into<String>) -> CliError {
        CliError::api(ErrorCode::Conflict, message)
    }

    /// A failure on this machine that is not the caller's input: a file that cannot be written,
    /// a program that cannot be started. Exit 1.
    pub fn local(message: impl Into<String>) -> CliError {
        CliError::client("local_failure", exit::FAILED, message)
    }

    /// The thing being watched ended badly. Exit 1.
    pub fn workload_failed(message: impl Into<String>) -> CliError {
        CliError::client(code::WORKLOAD_FAILED, exit::FAILED, message)
    }

    pub fn timeout(message: impl Into<String>) -> CliError {
        CliError::client(code::TIMEOUT, exit::TIMEOUT, message)
    }

    pub fn interrupted() -> CliError {
        CliError::client(
            code::INTERRUPTED,
            exit::INTERRUPTED,
            "Interrupted. Nothing was cancelled.",
        )
    }

    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> CliError {
        self.hint = Some(hint.into());
        self
    }

    #[must_use]
    pub fn with_violations(mut self, violations: Vec<Violation>) -> CliError {
        self.violations = violations;
        self
    }

    /// Prints the error on stderr: as `{"error": {...}}` on one line when `json` is set,
    /// otherwise as a sentence, each violation on its own line, and the hint.
    pub fn print(&self, json: bool, color: bool) {
        eprint!("{}", self.render(json, color));
    }

    /// The text [`CliError::print`] writes.
    pub fn render(&self, json: bool, color: bool) -> String {
        if json {
            let body = serde_json::to_string(&CliErrorBody { error: self })
                .unwrap_or_else(|_| format!("{{\"error\":{{\"code\":\"{}\"}}}}", self.code));
            return format!("{body}\n");
        }
        let mut s = String::new();
        let prefix = if color {
            "\x1b[1;31merror:\x1b[0m"
        } else {
            "error:"
        };
        s.push_str(&format!("{prefix} {}\n", self.message));
        for v in &self.violations {
            if v.field.is_empty() {
                s.push_str(&format!("  - {}\n", v.message));
            } else {
                s.push_str(&format!("  - {}: {}\n", v.field, v.message));
            }
        }
        if let Some(hint) = &self.hint {
            let label = if color {
                "\x1b[1mhint:\x1b[0m"
            } else {
                "hint:"
            };
            s.push_str(&format!("{label} {hint}\n"));
        }
        if let Some(id) = &self.request_id {
            s.push_str(&format!("request id: {id}\n"));
        }
        s
    }
}

impl From<ApiError> for CliError {
    fn from(e: ApiError) -> CliError {
        CliError {
            code: e.code.as_str().to_string(),
            message: e.message,
            hint: e.hint,
            retryable: e.retryable,
            violations: e.violations,
            request_id: e.request_id,
            exit: e.code.exit_code(),
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

/// Turns an I/O failure on a local path into an error that names the path.
pub fn io_error(what: &str, path: &std::path::Path, e: std::io::Error) -> CliError {
    CliError::local(format!("Could not {what} {}: {e}.", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_codes_keep_their_exit_status() {
        for code in ErrorCode::ALL {
            let e = CliError::api(code, "x");
            assert_eq!(e.exit, code.exit_code());
            assert_eq!(e.code, code.as_str());
        }
    }

    #[test]
    fn json_rendering_is_the_api_shape() {
        let e = CliError::validation(vec![Violation::new(
            "resources.cpu",
            "cpu_required",
            "Say how much CPU.",
        )])
        .hint("Pass --cpu.");
        let v: serde_json::Value = serde_json::from_str(&e.render(true, false)).unwrap();
        assert_eq!(v["error"]["code"], "validation_failed");
        assert_eq!(v["error"]["violations"][0]["field"], "resources.cpu");
        assert_eq!(v["error"]["hint"], "Pass --cpu.");
        assert_eq!(v["error"]["retryable"], false);
        assert!(v["error"].get("exit").is_none());
    }

    #[test]
    fn human_rendering_lists_each_violation() {
        let e = CliError::validation(vec![
            Violation::new("a", "x", "First."),
            Violation::new("", "y", "Second."),
        ])
        .hint("Fix them.");
        let text = e.render(false, false);
        assert!(text.starts_with("error: 2 things need fixing"));
        assert!(text.contains("  - a: First.\n"));
        assert!(text.contains("  - Second.\n"));
        assert!(text.ends_with("hint: Fix them.\n"));
    }
}
