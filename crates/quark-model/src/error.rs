//! The error contract.
//!
//! Every failed request answers with `{"error": {...}}`: a stable code, a sentence for people, and
//! where it helps a hint that says what to do next. The code decides the HTTP status and the
//! `quark` command's exit status, so scripts and agents can branch on it without reading prose.

use serde::{Deserialize, Serialize};

/// A stable, machine-readable error kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The request could not be read: bad JSON, a wrong type, an unknown field.
    InvalidRequest,
    /// The request was read and is wrong. `violations` lists each problem with its field.
    ValidationFailed,
    /// No credentials, or ones that are expired or revoked.
    Unauthenticated,
    /// Signed in, but this is not theirs to do.
    Forbidden,
    /// Their policy does not allow it. `violations` says which rule.
    PolicyDenied,
    NotFound,
    /// It clashes with the current state: a name that is taken, a job that already finished.
    Conflict,
    /// It would pass a compute-unit limit or another quota.
    QuotaExceeded,
    /// No node could ever run it as specified.
    Unschedulable,
    /// Too many requests. Wait for `Retry-After`.
    RateLimited,
    /// The platform has no admin yet.
    SetupRequired,
    /// A part this needs is not configured, like metrics or a Cloudflare integration.
    NotConfigured,
    /// The cluster or another dependency did not answer. Usually worth retrying.
    Unavailable,
    /// A bug or an unexpected failure on the server.
    Internal,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 14] = [
        ErrorCode::InvalidRequest,
        ErrorCode::ValidationFailed,
        ErrorCode::Unauthenticated,
        ErrorCode::Forbidden,
        ErrorCode::PolicyDenied,
        ErrorCode::NotFound,
        ErrorCode::Conflict,
        ErrorCode::QuotaExceeded,
        ErrorCode::Unschedulable,
        ErrorCode::RateLimited,
        ErrorCode::SetupRequired,
        ErrorCode::NotConfigured,
        ErrorCode::Unavailable,
        ErrorCode::Internal,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorCode::InvalidRequest => "invalid_request",
            ErrorCode::ValidationFailed => "validation_failed",
            ErrorCode::Unauthenticated => "unauthenticated",
            ErrorCode::Forbidden => "forbidden",
            ErrorCode::PolicyDenied => "policy_denied",
            ErrorCode::NotFound => "not_found",
            ErrorCode::Conflict => "conflict",
            ErrorCode::QuotaExceeded => "quota_exceeded",
            ErrorCode::Unschedulable => "unschedulable",
            ErrorCode::RateLimited => "rate_limited",
            ErrorCode::SetupRequired => "setup_required",
            ErrorCode::NotConfigured => "not_configured",
            ErrorCode::Unavailable => "unavailable",
            ErrorCode::Internal => "internal",
        }
    }

    pub const fn http_status(self) -> u16 {
        match self {
            ErrorCode::InvalidRequest => 400,
            ErrorCode::ValidationFailed | ErrorCode::Unschedulable => 422,
            ErrorCode::Unauthenticated => 401,
            ErrorCode::Forbidden | ErrorCode::PolicyDenied => 403,
            ErrorCode::NotFound => 404,
            ErrorCode::Conflict | ErrorCode::SetupRequired => 409,
            ErrorCode::QuotaExceeded | ErrorCode::RateLimited => 429,
            ErrorCode::NotConfigured => 501,
            ErrorCode::Unavailable => 503,
            ErrorCode::Internal => 500,
        }
    }

    /// The exit status of the `quark` command for this error. See [`exit`].
    pub const fn exit_code(self) -> i32 {
        match self {
            ErrorCode::InvalidRequest | ErrorCode::ValidationFailed | ErrorCode::Unschedulable => {
                exit::USAGE
            }
            ErrorCode::Forbidden | ErrorCode::PolicyDenied => exit::FORBIDDEN,
            ErrorCode::Unavailable | ErrorCode::Internal => exit::UNAVAILABLE,
            ErrorCode::NotConfigured => exit::NOT_CONFIGURED,
            ErrorCode::Unauthenticated | ErrorCode::SetupRequired => exit::UNAUTHENTICATED,
            ErrorCode::NotFound => exit::NOT_FOUND,
            ErrorCode::Conflict => exit::CONFLICT,
            ErrorCode::QuotaExceeded | ErrorCode::RateLimited => exit::LIMIT,
        }
    }

    /// Whether sending the same request again later can succeed without changing anything.
    pub const fn retryable(self) -> bool {
        matches!(self, ErrorCode::RateLimited | ErrorCode::Unavailable)
    }
}

/// Exit statuses of the `quark` command. They are part of the contract: scripts and agents branch on them.
pub mod exit {
    /// It worked. For a submission: it was accepted, which is not the same as the job succeeding.
    pub const OK: i32 = 0;
    /// The thing asked about failed: a job that `wait` watched ended badly, an operation errored.
    pub const FAILED: i32 = 1;
    /// The command line or a spec is wrong. Fix the input; retrying unchanged will not help.
    pub const USAGE: i32 = 2;
    /// Not allowed by role or policy. Do not look for another way round; ask an admin.
    pub const FORBIDDEN: i32 = 3;
    /// The server or the cluster could not be reached, or failed. The outcome of a write may be unknown.
    pub const UNAVAILABLE: i32 = 4;
    /// Not signed in, or the token expired. Run `quark auth login`.
    pub const UNAUTHENTICATED: i32 = 5;
    /// No such job, service, user or other target.
    pub const NOT_FOUND: i32 = 6;
    /// It clashes with the current state. Fetch the state and decide again.
    pub const CONFLICT: i32 = 7;
    /// A compute-unit limit, another quota or a rate limit stands in the way.
    pub const LIMIT: i32 = 8;
    /// A `wait` reached its deadline before the thing finished. Nothing was cancelled.
    pub const TIMEOUT: i32 = 9;
    /// This server does not offer what was asked for: the part that serves it is switched off.
    /// Nothing happened and trying again will not help; an admin switches it on.
    pub const NOT_CONFIGURED: i32 = 10;
    /// Interrupted from the keyboard. Nothing was cancelled.
    pub const INTERRUPTED: i32 = 130;
}

/// One thing wrong with a request, pinned to the field it is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Violation {
    /// The path of the field, like `resources.memory` or `jobs[1].after`. Empty for the request as a whole.
    pub field: String,
    /// A stable code like `memory_over_limit`.
    pub code: String,
    /// A sentence for people.
    pub message: String,
}

impl Violation {
    pub fn new(
        field: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Violation {
        Violation {
            field: field.into(),
            code: code.into(),
            message: message.into(),
        }
    }

    /// The same violation with its field nested under `prefix`, for specs inside a manifest.
    #[must_use]
    pub fn under(mut self, prefix: &str) -> Violation {
        self.field = if self.field.is_empty() {
            prefix.to_string()
        } else {
            format!("{prefix}.{}", self.field)
        };
        self
    }
}

/// The body of a failed request, inside [`ErrorBody`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    pub code: ErrorCode,
    /// What went wrong, in a sentence.
    pub message: String,
    /// What to do about it, when there is something to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Sending the same request again later can succeed.
    #[serde(default)]
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<Violation>,
    /// Identifies the request in the server's logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> ApiError {
        ApiError {
            code,
            message: message.into(),
            hint: None,
            retryable: code.retryable(),
            violations: Vec::new(),
            request_id: None,
        }
    }

    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> ApiError {
        self.hint = Some(hint.into());
        self
    }

    #[must_use]
    pub fn violations(mut self, violations: Vec<Violation>) -> ApiError {
        self.violations = violations;
        self
    }

    pub fn invalid(message: impl Into<String>) -> ApiError {
        ApiError::new(ErrorCode::InvalidRequest, message)
    }

    /// A validation failure. The message summarises; the violations carry the detail.
    pub fn validation(violations: Vec<Violation>) -> ApiError {
        let message = match violations.as_slice() {
            [one] => one.message.clone(),
            many => format!(
                "{} things need fixing: {}",
                many.len(),
                many.iter()
                    .map(|v| v.message.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        };
        ApiError::new(ErrorCode::ValidationFailed, message).violations(violations)
    }

    /// A policy refusal. The message summarises; the violations carry the detail.
    pub fn policy(violations: Vec<Violation>) -> ApiError {
        let message = match violations.as_slice() {
            [one] => one.message.clone(),
            many => many
                .iter()
                .map(|v| v.message.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        };
        ApiError::new(ErrorCode::PolicyDenied, message).violations(violations)
    }

    pub fn unauthenticated() -> ApiError {
        ApiError::new(ErrorCode::Unauthenticated, "You are not signed in.")
            .hint("Sign in, or pass an API token: run quark auth login.")
    }

    pub fn forbidden(message: impl Into<String>) -> ApiError {
        ApiError::new(ErrorCode::Forbidden, message)
    }

    /// `what` is a short description like `job j-4kz7n2qf8m`.
    pub fn not_found(what: impl std::fmt::Display) -> ApiError {
        ApiError::new(ErrorCode::NotFound, format!("There is no {what}."))
    }

    pub fn conflict(message: impl Into<String>) -> ApiError {
        ApiError::new(ErrorCode::Conflict, message)
    }

    pub fn quota(message: impl Into<String>) -> ApiError {
        ApiError::new(ErrorCode::QuotaExceeded, message)
    }

    pub fn unavailable(message: impl Into<String>) -> ApiError {
        ApiError::new(ErrorCode::Unavailable, message)
    }

    pub fn not_configured(message: impl Into<String>) -> ApiError {
        ApiError::new(ErrorCode::NotConfigured, message)
    }

    /// An unexpected failure. The detail belongs in the server's log, not in the response.
    pub fn internal() -> ApiError {
        ApiError::new(ErrorCode::Internal, "Something went wrong on the server.")
            .hint("Try again. If it keeps happening, give an admin the request id.")
    }
}

/// The JSON body of every failed request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ApiError,
}

/// A page of a list. Pass `next_cursor` back as `cursor` for the next page; `null` means the end.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    pub fn complete(items: Vec<T>) -> Page<T> {
        Page {
            items,
            next_cursor: None,
        }
    }
}

/// The default and the largest page size of list endpoints.
pub const PAGE_DEFAULT: u32 = 50;
pub const PAGE_MAX: u32 = 500;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_a_status_an_exit_and_a_name() {
        for code in ErrorCode::ALL {
            assert!((400..600).contains(&code.http_status()), "{code:?}");
            assert!(code.exit_code() > 0, "{code:?}");
            assert_eq!(
                serde_json::to_string(&code).unwrap(),
                format!("\"{}\"", code.as_str())
            );
        }
        assert_eq!(ErrorCode::QuotaExceeded.exit_code(), exit::LIMIT);
        assert_eq!(ErrorCode::NotFound.http_status(), 404);
        assert!(ErrorCode::Unavailable.retryable());
        assert!(!ErrorCode::ValidationFailed.retryable());
    }

    #[test]
    fn error_body_shape() {
        let e = ApiError::validation(vec![Violation::new(
            "resources.memory",
            "memory_required",
            "Say how much memory each worker needs, like 4Gi.",
        )]);
        let v = serde_json::to_value(ErrorBody { error: e.clone() }).unwrap();
        assert_eq!(v["error"]["code"], "validation_failed");
        assert_eq!(
            v["error"]["message"],
            "Say how much memory each worker needs, like 4Gi."
        );
        assert_eq!(v["error"]["violations"][0]["field"], "resources.memory");
        assert_eq!(v["error"]["retryable"], false);
        assert!(v["error"].get("hint").is_none());
        assert_eq!(serde_json::from_value::<ErrorBody>(v).unwrap().error, e);
    }

    #[test]
    fn several_violations_are_summarised() {
        let e = ApiError::validation(vec![
            Violation::new("a", "x", "First."),
            Violation::new("b", "y", "Second."),
        ]);
        assert_eq!(e.message, "2 things need fixing: First. Second.");
        assert_eq!(e.violations.len(), 2);
    }

    #[test]
    fn violations_nest_under_a_prefix() {
        assert_eq!(
            Violation::new("resources.cpu", "c", "m")
                .under("jobs[1]")
                .field,
            "jobs[1].resources.cpu"
        );
        assert_eq!(
            Violation::new("", "c", "m").under("jobs[1]").field,
            "jobs[1]"
        );
    }

    #[test]
    fn pages() {
        let p = Page::complete(vec![1, 2]);
        assert_eq!(serde_json::to_string(&p).unwrap(), r#"{"items":[1,2]}"#);
    }
}
