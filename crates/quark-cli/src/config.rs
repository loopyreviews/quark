//! Contexts: the servers this machine talks to, each with its own credentials.
//!
//! The file is `<config dir>/quark/config.json` (`~/.config/quark` on Linux,
//! `~/Library/Application Support/quark` on macOS), or `$QUARK_CONFIG_DIR/config.json`. It holds
//! tokens, so it is written with mode 0600 in a 0700 directory, through a temporary file and a
//! rename so a crash never leaves half a file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CliError, Result, io_error};

/// One server and how to sign in to it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextEntry {
    /// The base address, like `https://quark.example.com`.
    pub server: String,
    /// The API token. Never printed by `context list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The username the token belongs to, learned at sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The token's id, so `auth logout` can revoke it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
}

/// The whole configuration file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default)]
    pub contexts: BTreeMap<String, ContextEntry>,
}

/// The directory of the command's own files: configuration, skill records, upload state.
pub fn config_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("QUARK_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    dirs::config_dir().map(|d| d.join("quark")).ok_or_else(|| {
        CliError::local("Could not find a configuration directory for this user.")
            .hint("Set QUARK_CONFIG_DIR to a directory the command may write to.")
    })
}

impl Config {
    pub fn path() -> Result<PathBuf> {
        Ok(config_dir()?.join("config.json"))
    }

    /// Reads the file; a missing file is an empty configuration.
    pub fn load() -> Result<Config> {
        Config::load_from(&Config::path()?)
    }

    pub fn load_from(path: &Path) -> Result<Config> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                CliError::local(format!(
                    "The configuration file {} is not valid: {e}.",
                    path.display()
                ))
                .hint("Fix or remove the file; quark context add recreates it.")
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(io_error("read", path, e)),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Config::path()?)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        let body = serde_json::to_vec_pretty(self)
            .map_err(|e| CliError::local(format!("Could not encode the configuration: {e}.")))?;
        write_private(path, &body)
    }

    /// The name of the context to use: the flag, then `QUARK_CONTEXT`, then the current one.
    pub fn selected(&self, flag: Option<&str>) -> Option<String> {
        flag.map(str::to_string)
            .or_else(|| {
                std::env::var("QUARK_CONTEXT")
                    .ok()
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| self.current.clone())
    }
}

/// Writes a file only its owner can read, atomically.
pub fn write_private(path: &Path, body: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io_error("create", dir, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Only tighten a directory the command created for itself; never chmod a shared one.
        if dir.file_name().is_some_and(|n| n == "quark")
            || std::env::var_os("QUARK_CONFIG_DIR").is_some()
        {
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| io_error("write to", dir, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o600))
            .map_err(|e| io_error("protect", tmp.path(), e))?;
    }
    use std::io::Write;
    tmp.write_all(body)
        .map_err(|e| io_error("write", path, e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| io_error("write", path, e))?;
    tmp.persist(path)
        .map_err(|e| io_error("write", path, e.error))?;
    Ok(())
}

/// Where requests go and with what credential, after flags, environment and file are combined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The context name, when one was used.
    pub context: Option<String>,
    pub server: String,
    pub token: Option<String>,
    pub username: Option<String>,
    pub token_id: Option<String>,
    /// Where the server address came from, for `doctor` and `auth status`.
    pub server_source: &'static str,
    pub token_source: &'static str,
}

/// Combines `--context`, `QUARK_SERVER`, `QUARK_TOKEN` (or `QUARK_TOKEN_FILE`) and the file.
/// The environment wins over the file, so a script can point one command elsewhere.
pub fn resolve(config: &Config, context_flag: Option<&str>) -> Result<Resolved> {
    let name = config.selected(context_flag);
    let entry = match &name {
        Some(n) => match config.contexts.get(n) {
            Some(e) => Some(e.clone()),
            None if context_flag.is_some() || std::env::var_os("QUARK_CONTEXT").is_some() => {
                return Err(CliError::not_found(format!("There is no context named \"{n}\".")).hint(format!(
                    "Known contexts: {}. Add one with quark context add {n} --server <url>.",
                    known(config)
                )));
            }
            None => None,
        },
        None => None,
    };
    let env_server = std::env::var("QUARK_SERVER")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let (server, server_source) = match (&env_server, &entry) {
        (Some(s), _) => (s.trim().trim_end_matches('/').to_string(), "QUARK_SERVER"),
        (None, Some(e)) => (e.server.trim_end_matches('/').to_string(), "context"),
        (None, None) => {
            return Err(CliError::api(
                quark_model::ErrorCode::Unauthenticated,
                "No Quark server is configured.",
            )
            .hint("Run quark auth login --server https://quark.example.com, or set QUARK_SERVER and QUARK_TOKEN."));
        }
    };
    let (token, token_source) = if let Some(t) = std::env::var("QUARK_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty())
    {
        (Some(t.trim().to_string()), "QUARK_TOKEN")
    } else if let Some(path) = std::env::var_os("QUARK_TOKEN_FILE").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        let t = std::fs::read_to_string(&path)
            .map_err(|e| io_error("read the token file", &path, e))?;
        (Some(t.trim().to_string()), "QUARK_TOKEN_FILE")
    } else if env_server.is_some()
        && entry
            .as_ref()
            .is_none_or(|e| e.server.trim_end_matches('/') != server)
    {
        // A server from the environment that is not the context's server must not get the
        // context's token: that would hand one server's credential to another.
        (None, "none")
    } else {
        (
            entry.as_ref().and_then(|e| e.token.clone()),
            if entry.as_ref().is_some_and(|e| e.token.is_some()) {
                "context"
            } else {
                "none"
            },
        )
    };
    let from_context = token_source == "context";
    Ok(Resolved {
        context: name.filter(|_| entry.is_some()),
        server,
        token,
        username: entry
            .as_ref()
            .filter(|_| from_context)
            .and_then(|e| e.username.clone()),
        token_id: entry
            .as_ref()
            .filter(|_| from_context)
            .and_then(|e| e.token_id.clone()),
        server_source,
        token_source,
    })
}

fn known(config: &Config) -> String {
    if config.contexts.is_empty() {
        "none".into()
    } else {
        config
            .contexts
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Checks a server address and normalises it: a scheme is required, a trailing slash dropped.
pub fn normalise_server(raw: &str) -> Result<String> {
    let s = raw.trim().trim_end_matches('/');
    let url = url::Url::parse(s).map_err(|_| {
        CliError::usage(format!("\"{raw}\" is not a server address."))
            .hint("Write the full address with its scheme, like https://quark.example.com or http://localhost:8080.")
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(
            CliError::usage(format!("\"{raw}\" is not an http or https address."))
                .hint("Write the full address with its scheme, like https://quark.example.com."),
        );
    }
    Ok(s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_privately_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quark").join("config.json");
        let mut c = Config::default();
        c.contexts.insert(
            "dev".into(),
            ContextEntry {
                server: "http://localhost:8080".into(),
                token: Some("qk_x".into()),
                ..Default::default()
            },
        );
        c.current = Some("dev".into());
        c.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).unwrap(), c);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Config::load_from(&dir.path().join("nope.json")).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn server_addresses() {
        assert_eq!(
            normalise_server("https://q.example.com/").unwrap(),
            "https://q.example.com"
        );
        assert!(normalise_server("q.example.com").is_err());
        assert!(normalise_server("ftp://q.example.com").is_err());
    }
}
