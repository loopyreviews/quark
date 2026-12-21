//! Identifiers and names.
//!
//! Ids are short, lowercase and safe to paste into a shell or a URL: a kind prefix and ten
//! base32 characters (`j-4kz7n2qf8m`). Names chosen by people are DNS labels, because they end up
//! in Kubernetes object names and in hostnames.

use std::fmt;

/// Crockford base32 without the letters that are easy to misread.
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
const ID_BODY_LEN: usize = 10;

/// What an id names. The prefix is part of the id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdKind {
    User,
    Job,
    Service,
    Token,
    Invite,
    Dashboard,
    Integration,
    Control,
    Volume,
    Operation,
    Plan,
}

impl IdKind {
    pub const fn prefix(self) -> &'static str {
        match self {
            IdKind::User => "u",
            IdKind::Job => "j",
            IdKind::Service => "s",
            IdKind::Token => "t",
            IdKind::Invite => "inv",
            IdKind::Dashboard => "d",
            IdKind::Integration => "int",
            IdKind::Control => "c",
            IdKind::Volume => "v",
            IdKind::Operation => "op",
            IdKind::Plan => "pl",
        }
    }
}

/// A fresh random id of the given kind, like `j-4kz7n2qf8m`. Fifty bits of entropy; the store
/// still enforces uniqueness and retries on the rare collision.
pub fn new_id(kind: IdKind) -> String {
    let bytes: [u8; ID_BODY_LEN] = rand::random();
    let mut id = String::with_capacity(kind.prefix().len() + 1 + ID_BODY_LEN);
    id.push_str(kind.prefix());
    id.push('-');
    for b in bytes {
        id.push(ALPHABET[usize::from(b & 31)] as char);
    }
    id
}

/// True when `s` looks like an id of `kind`: the right prefix and a body from the id alphabet.
pub fn is_id(kind: IdKind, s: &str) -> bool {
    s.strip_prefix(kind.prefix())
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|body| {
            body.len() == ID_BODY_LEN && body.bytes().all(|b| ALPHABET.contains(&b))
        })
}

/// Why a name was refused. The message says what a valid one looks like.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub struct NameError {
    pub what: &'static str,
    pub input: String,
    pub reason: String,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} \"{}\" {}", self.what, self.input, self.reason)
    }
}

fn check_label(what: &'static str, s: &str, max: usize) -> Result<(), NameError> {
    let fail = |reason: String| {
        Err(NameError {
            what,
            input: s.to_string(),
            reason,
        })
    };
    if s.is_empty() {
        return fail("is empty".into());
    }
    if s.len() > max {
        return fail(format!("is longer than {max} characters"));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return fail("may only contain lowercase letters, digits and hyphens".into());
    }
    if !s.as_bytes()[0].is_ascii_lowercase() {
        return fail("must start with a letter".into());
    }
    if s.ends_with('-') {
        return fail("must not end with a hyphen".into());
    }
    if s.contains("--") {
        return fail("must not contain two hyphens in a row".into());
    }
    Ok(())
}

/// Usernames become namespaces (`quark-<username>`) and the last part of service hostnames
/// (`<service>-<username>`), so they are short DNS labels.
pub const USERNAME_MAX: usize = 24;
/// Job, service, secret, volume and pipeline names.
pub const NAME_MAX: usize = 40;

/// Names nobody may register: they collide with routes, hostnames or system accounts.
const RESERVED_USERNAMES: &[&str] = &[
    "admin",
    "api",
    "app",
    "auth",
    "dashboard",
    "gateway",
    "grafana",
    "internal",
    "library",
    "login",
    "me",
    "metrics",
    "platform",
    "prometheus",
    "public",
    "quark",
    "quark-pull",
    "registry",
    "root",
    "static",
    "system",
    "v2",
    "www",
];

pub fn validate_username(s: &str) -> Result<(), NameError> {
    check_label("username", s, USERNAME_MAX)?;
    if s.len() < 2 {
        return Err(NameError {
            what: "username",
            input: s.into(),
            reason: "is shorter than 2 characters".into(),
        });
    }
    if RESERVED_USERNAMES.contains(&s) {
        return Err(NameError {
            what: "username",
            input: s.into(),
            reason: "is reserved".into(),
        });
    }
    Ok(())
}

/// Validates the name of a job, service, secret, volume or pipeline.
pub fn validate_name(what: &'static str, s: &str) -> Result<(), NameError> {
    check_label(what, s, NAME_MAX)
}

/// Environment variable names a spec may set. `QUARK_*` is reserved for what the platform injects.
pub fn validate_env_name(s: &str) -> Result<(), NameError> {
    let fail = |reason: &str| {
        Err(NameError {
            what: "environment variable",
            input: s.to_string(),
            reason: reason.into(),
        })
    };
    if s.is_empty() {
        return fail("is empty");
    }
    if s.len() > 128 {
        return fail("is longer than 128 characters");
    }
    let mut bytes = s.bytes();
    let first = bytes.next().unwrap_or(b'0');
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return fail("must start with a letter or an underscore");
    }
    if !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return fail("may only contain letters, digits and underscores");
    }
    if s.starts_with("QUARK_") {
        return fail("starts with QUARK_, which the platform sets itself");
    }
    Ok(())
}

/// The Kubernetes namespace that holds a user's workloads.
pub fn user_namespace(username: &str) -> String {
    format!("quark-{username}")
}

/// The left-most label of a service's hostname: `<service>-<username>`.
pub fn service_host_label(service: &str, username: &str) -> String {
    format!("{service}-{username}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_have_a_prefix_and_a_safe_body() {
        for kind in [
            IdKind::Job,
            IdKind::Service,
            IdKind::Invite,
            IdKind::Operation,
        ] {
            let id = new_id(kind);
            assert!(is_id(kind, &id), "{id}");
            assert!(id.starts_with(kind.prefix()));
        }
        assert!(!is_id(IdKind::Job, "s-0123456789"));
        assert!(!is_id(IdKind::Job, "j-012345678"));
        assert!(!is_id(IdKind::Job, "j-01234567il"));
        assert!(!is_id(IdKind::Job, "j0123456789"));
    }

    #[test]
    fn ids_do_not_repeat() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..2000 {
            assert!(seen.insert(new_id(IdKind::Job)));
        }
    }

    #[test]
    fn usernames() {
        for ok in ["ada", "grace-h", "user42", "ab"] {
            assert!(validate_username(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "a",
            "Ada",
            "4chan",
            "-ada",
            "ada-",
            "a--b",
            "a_b",
            "admin",
            "quark",
            "averyveryverylongusername-x",
        ] {
            assert!(validate_username(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_and_env() {
        assert!(validate_name("job", "train-resnet-50").is_ok());
        assert!(validate_name("job", "Train").is_err());
        assert!(validate_name("job", &"x".repeat(NAME_MAX + 1)).is_err());
        assert!(validate_env_name("LEARNING_RATE").is_ok());
        assert!(validate_env_name("_x1").is_ok());
        assert!(validate_env_name("1X").is_err());
        assert!(validate_env_name("A-B").is_err());
        assert!(validate_env_name("QUARK_JOB_ID").is_err());
        assert_eq!(user_namespace("ada"), "quark-ada");
        assert_eq!(service_host_label("demo", "ada"), "demo-ada");
    }
}
