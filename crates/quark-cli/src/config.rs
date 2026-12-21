//! Profiles: the servers this machine talks to, each with its own credentials.
//!
//! The file is `<config dir>/quark/config.json` (`~/.config/quark` on Linux,
//! `~/Library/Application Support/quark` on macOS), or `$QUARK_CONFIG_DIR/config.json`. It holds
//! tokens, so it is written with mode 0600 in a 0700 directory, through a temporary file and a
//! rename so a crash never leaves half a file.
//!
//! A profile was called a context before 0.2, and the file still says so: its keys are `current`
//! and `contexts`. That is deliberate. An older `quark` reading the same file keeps working, and
//! nobody has a file to migrate. Only the words the command speaks changed, so the old ones
//! (`quark context`, `--context`, `QUARK_CONTEXT`) are still understood.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CliError, Result, io_error};

/// What `server_source` and `token_source` say when the value came from the saved profile. The
/// word is from when a profile was a context; `quark auth status --json` prints it and scripts
/// compare against it, so it stays. People are shown [`source_words`] instead.
pub const FROM_PROFILE: &str = "context";

/// One server and how to sign in to it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// The base address, like `https://quark.example.com`.
    pub server: String,
    /// The API token. Never printed by `profile list`.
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
    /// The profile commands use when nothing else names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// The profiles by name. On disk the key is `contexts`: see the module's comment.
    #[serde(default, rename = "contexts")]
    pub profiles: BTreeMap<String, Profile>,
}

/// Where the choice of profile came from, most specific first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chosen {
    /// `--profile`, or `--context`, its older name.
    Flag,
    /// The named environment variable: `QUARK_PROFILE`, or `QUARK_CONTEXT`, its older name.
    Env(&'static str),
    /// The profile `quark profile use` or the last sign-in made current.
    Saved,
}

/// The profile a command uses and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub name: String,
    pub from: Chosen,
}

/// The profile the environment names: `QUARK_PROFILE`, or else `QUARK_CONTEXT`, which older
/// versions read. An empty variable counts as unset.
pub fn env_profile() -> Option<(&'static str, String)> {
    ["QUARK_PROFILE", "QUARK_CONTEXT"]
        .into_iter()
        .find_map(|var| {
            std::env::var(var)
                .ok()
                .filter(|s| !s.is_empty())
                .map(|name| (var, name))
        })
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
                .hint("Fix or remove the file; quark auth login recreates it.")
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

    /// The profile to use: the flag, then `QUARK_PROFILE` (then `QUARK_CONTEXT`), then the
    /// current one. The name may be of a profile that does not exist.
    pub fn selected(&self, flag: Option<&str>) -> Option<Selection> {
        if let Some(name) = flag {
            return Some(Selection {
                name: name.to_string(),
                from: Chosen::Flag,
            });
        }
        if let Some((var, name)) = env_profile() {
            return Some(Selection {
                name,
                from: Chosen::Env(var),
            });
        }
        self.current.clone().map(|name| Selection {
            name,
            from: Chosen::Saved,
        })
    }

    /// The error for a name that is not a profile.
    pub fn no_such_profile(&self, name: &str) -> CliError {
        CliError::not_found(format!("There is no profile named \"{name}\".")).hint(format!(
            "Known profiles: {}. Add one with quark profile add {name} --server <url>.",
            self.known()
        ))
    }

    fn known(&self) -> String {
        if self.profiles.is_empty() {
            "none".into()
        } else {
            self.profiles.keys().cloned().collect::<Vec<_>>().join(", ")
        }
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
    /// The profile's name, when one was used.
    pub profile: Option<String>,
    pub server: String,
    pub token: Option<String>,
    pub username: Option<String>,
    pub token_id: Option<String>,
    /// Where the server address came from, for `doctor` and `auth status`.
    pub server_source: &'static str,
    pub token_source: &'static str,
}

/// Combines `--profile`, `QUARK_PROFILE`, `QUARK_SERVER`, `QUARK_TOKEN` (or `QUARK_TOKEN_FILE`)
/// and the file. The environment wins over the file, so a script can point one command elsewhere.
pub fn resolve(config: &Config, profile_flag: Option<&str>) -> Result<Resolved> {
    let selection = config.selected(profile_flag);
    let entry = match &selection {
        Some(s) => match config.profiles.get(&s.name) {
            Some(e) => Some(e.clone()),
            // A name someone gave must exist. A stale `current` is only a file out of date.
            None if s.from != Chosen::Saved => return Err(config.no_such_profile(&s.name)),
            None => None,
        },
        None => None,
    };
    let env_server = std::env::var("QUARK_SERVER")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let (server, server_source) = match (&env_server, &entry) {
        (Some(s), _) => (s.trim().trim_end_matches('/').to_string(), "QUARK_SERVER"),
        (None, Some(e)) => (e.server.trim_end_matches('/').to_string(), FROM_PROFILE),
        (None, None) if config.profiles.is_empty() => {
            return Err(CliError::api(
                quark_model::ErrorCode::Unauthenticated,
                "No Quark server is configured.",
            )
            .hint("Run quark auth login --server https://quark.example.com, or set QUARK_SERVER and QUARK_TOKEN."));
        }
        (None, None) => {
            return Err(CliError::api(
                quark_model::ErrorCode::Unauthenticated,
                "No profile is selected.",
            )
            .hint(format!(
                "Choose one with quark profile use <name>, or pass --profile <name>. Known profiles: {}.",
                config.known()
            )));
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
        // A server from the environment that is not the profile's server must not get the
        // profile's token: that would hand one server's credential to another. The comparison
        // is of the text, on purpose: two spellings of one address get no token rather than
        // a guess.
        (None, "none")
    } else {
        (
            entry.as_ref().and_then(|e| e.token.clone()),
            if entry.as_ref().is_some_and(|e| e.token.is_some()) {
                FROM_PROFILE
            } else {
                "none"
            },
        )
    };
    let from_profile = token_source == FROM_PROFILE;
    Ok(Resolved {
        profile: selection.map(|s| s.name).filter(|_| entry.is_some()),
        server,
        token,
        username: entry
            .as_ref()
            .filter(|_| from_profile)
            .and_then(|e| e.username.clone()),
        token_id: entry
            .as_ref()
            .filter(|_| from_profile)
            .and_then(|e| e.token_id.clone()),
        server_source,
        token_source,
    })
}

/// A `server_source` or `token_source` as people read it: `profile staging`, `QUARK_SERVER`.
pub fn source_words(source: &str, profile: Option<&str>) -> String {
    match (source, profile) {
        (FROM_PROFILE, Some(name)) => format!("profile {name}"),
        (FROM_PROFILE, None) => "the profile".to_string(),
        (other, _) => other.to_string(),
    }
}

/// Checks a name for a new profile. Lowercase letters, digits, dots and hyphens, so that the
/// host of any server is a name, an IP address included, and every name is safe in a flag, an
/// environment variable and a shell prompt.
pub fn validate_profile_name(name: &str) -> Result<()> {
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let ok = name.len() <= PROFILE_NAME_MAX
        && edge(name.chars().next())
        && edge(name.chars().last())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(
            CliError::usage(format!("\"{name}\" cannot be a profile's name.")).hint(format!(
                "Use lowercase letters, digits, dots and hyphens, starting and ending with a letter or digit, at most {PROFILE_NAME_MAX} characters."
            )),
        )
    }
}

const PROFILE_NAME_MAX: usize = 63;

/// Host labels that say nothing about which server it is.
const PLAIN_LABELS: [&str; 3] = ["quark", "www", "api"];

/// The name a sign-in gives a new profile when none was chosen: the first label of the server's
/// host that tells servers apart. `https://quark.example.com` is `example`,
/// `https://quark.staging.example.com` is `staging`, `http://localhost:8080` is `localhost`, and
/// an IP address is the address.
pub fn name_from_server(server: &str) -> String {
    let url = url::Url::parse(server.trim()).ok();
    let raw = match url.as_ref().and_then(|u| u.host()) {
        Some(url::Host::Domain(domain)) => {
            let labels: Vec<&str> = domain.split('.').filter(|l| !l.is_empty()).collect();
            labels
                .iter()
                .find(|l| !PLAIN_LABELS.contains(&l.to_ascii_lowercase().as_str()))
                .or(labels.first())
                .map(|l| l.to_ascii_lowercase())
                .unwrap_or_default()
        }
        Some(url::Host::Ipv4(a)) => a.to_string(),
        Some(url::Host::Ipv6(a)) => a.to_string(),
        None => String::new(),
    };
    // Whatever the host held (an IPv6 address has colons), the result must pass
    // `validate_profile_name`.
    let mut name: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    name.truncate(PROFILE_NAME_MAX);
    let name = name.trim_matches(|c| c == '-' || c == '.');
    if name.is_empty() {
        "server".to_string()
    } else {
        name.to_string()
    }
}

/// `base` if no profile has that name, else `base-2`, `base-3` and so on: the first that is free.
pub fn free_name(config: &Config, base: &str) -> String {
    if !config.profiles.contains_key(base) {
        return base.to_string();
    }
    let mut n = 2usize;
    loop {
        let suffix = format!("-{n}");
        let room = PROFILE_NAME_MAX
            .saturating_sub(suffix.len())
            .min(base.len());
        let stem = base[..room].trim_end_matches(['-', '.']);
        let name = format!("{stem}{suffix}");
        if !config.profiles.contains_key(&name) {
            return name;
        }
        n += 1;
    }
}

/// True when two addresses are the same server: the scheme, host, port (the scheme's default
/// when left out) and path agree. Used to find the profile a sign-in belongs to, never to decide
/// where a token may go: [`resolve`] compares the text for that.
pub fn same_server(a: &str, b: &str) -> bool {
    let key = |s: &str| {
        let url = url::Url::parse(s.trim()).ok()?;
        Some((
            url.scheme().to_string(),
            url.host_str()?.to_ascii_lowercase(),
            url.port_or_known_default(),
            url.path().trim_end_matches('/').to_string(),
        ))
    };
    match (key(a), key(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/'),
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

    fn profile(server: &str) -> Profile {
        Profile {
            server: server.into(),
            ..Default::default()
        }
    }

    #[test]
    fn saves_privately_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quark").join("config.json");
        let mut c = Config::default();
        c.profiles.insert(
            "dev".into(),
            Profile {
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

    /// The file is the one older versions wrote and read: `current` and `contexts`.
    #[test]
    fn the_file_keeps_the_keys_it_had_before_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let old = r#"{"current": "default", "contexts": {"default": {"server": "https://quark.example.com", "token": "qk_x", "username": "ada", "token_id": "t-1"}}}"#;
        std::fs::write(&path, old).unwrap();
        let c = Config::load_from(&path).unwrap();
        assert_eq!(c.current.as_deref(), Some("default"));
        assert_eq!(c.profiles["default"].server, "https://quark.example.com");
        assert_eq!(c.profiles["default"].token.as_deref(), Some("qk_x"));

        c.save_to(&path).unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            serde_json::from_str::<serde_json::Value>(old).unwrap(),
            "writing it back changes nothing an older quark reads"
        );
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

    #[test]
    fn a_new_profile_is_named_after_its_servers_host() {
        for (server, name) in [
            ("https://quark.example.com", "example"),
            ("https://quark.staging.example.com", "staging"),
            ("https://example.com", "example"),
            ("https://www.example.com", "example"),
            ("https://api.quark.example.com", "example"),
            ("https://lab.example.com:8443/quark", "lab"),
            ("https://QUARK.Example.COM", "example"),
            ("http://localhost:8080", "localhost"),
            ("http://127.0.0.1:8080", "127.0.0.1"),
            ("http://192.0.2.7", "192.0.2.7"),
            ("http://[::1]:8080", "1"),
            ("http://[fd00::12]:8080", "fd00--12"),
            // Nothing but plain labels: the first one has to do.
            ("http://quark:8080", "quark"),
            ("http://api.quark", "api"),
            ("https://my_cluster.example.com", "my-cluster"),
            ("not an address", "server"),
        ] {
            let got = name_from_server(server);
            assert_eq!(got, name, "{server}");
            validate_profile_name(&got).unwrap_or_else(|e| panic!("{server}: {}", e.message));
        }
        let long = format!("https://{}.example.com", "a".repeat(63));
        assert_eq!(name_from_server(&long), "a".repeat(63));
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let mut c = Config::default();
        assert_eq!(free_name(&c, "example"), "example");
        c.profiles
            .insert("example".into(), profile("https://quark.example.com"));
        assert_eq!(free_name(&c, "example"), "example-2");
        c.profiles
            .insert("example-2".into(), profile("https://quark.example.org"));
        assert_eq!(free_name(&c, "example"), "example-3");
        // A name already as long as a name may be makes room for the number.
        let long = "a".repeat(63);
        c.profiles.insert(long.clone(), profile("https://a.test"));
        let next = free_name(&c, &long);
        assert_eq!(next, format!("{}-2", "a".repeat(61)));
        validate_profile_name(&next).unwrap();
    }

    #[test]
    fn profile_names() {
        for good in ["example", "staging-2", "127.0.0.1", "a", "9", "lab.example"] {
            validate_profile_name(good).unwrap_or_else(|e| panic!("{good}: {}", e.message));
        }
        let long = "a".repeat(64);
        for bad in [
            "",
            "Example",
            "-a",
            "a-",
            ".a",
            "a.",
            "a b",
            "a/b",
            "a_b",
            "a:b",
            long.as_str(),
        ] {
            assert!(validate_profile_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn two_spellings_of_one_server_are_the_same_server() {
        assert!(same_server(
            "https://quark.example.com",
            "https://quark.example.com/"
        ));
        assert!(same_server(
            "https://quark.example.com",
            "https://quark.example.com:443"
        ));
        assert!(same_server(
            "https://Quark.Example.com",
            "https://quark.example.com"
        ));
        assert!(same_server("http://localhost:80", "http://localhost"));
        assert!(!same_server(
            "https://quark.example.com",
            "http://quark.example.com"
        ));
        assert!(!same_server(
            "https://quark.example.com",
            "https://quark.example.com:8443"
        ));
        assert!(!same_server(
            "https://quark.example.com",
            "https://quark.example.org"
        ));
        assert!(!same_server(
            "https://example.com/a",
            "https://example.com/b"
        ));
    }

    #[test]
    fn sources_read_as_words() {
        assert_eq!(source_words(FROM_PROFILE, Some("lab")), "profile lab");
        assert_eq!(source_words(FROM_PROFILE, None), "the profile");
        assert_eq!(source_words("QUARK_SERVER", Some("lab")), "QUARK_SERVER");
    }
}
