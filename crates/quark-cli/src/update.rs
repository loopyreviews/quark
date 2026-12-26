//! Keeping the command itself up to date.
//!
//! Every release publishes a small feed, `latest.json`, beside its tarballs:
//!
//! ```json
//! {"version": "0.2.1",
//!  "assets": {"aarch64-apple-darwin": {"url": "https://...", "sha256": "...", "size": 1234}}}
//! ```
//!
//! `quark update` reads the feed and, when it names a newer version, updates this copy the way
//! this copy was installed: through Homebrew, or by putting the release's executable in place of
//! this one after checking the download's size and SHA-256. A copy built from source is never
//! replaced.
//!
//! Ordinary commands start the same check by themselves, at most once a day, in a process that
//! has left the terminal: [`before_command`] decides, [`run_background`] is that process. It may
//! never slow down, block or print into the command that started it. What it finds is written
//! to `<config dir>/update/`:
//!
//! - `settings.json`: whether automatic updates are on (`quark update --auto`).
//! - `state.json`: when the feed was last read and what came of it.
//! - `lock`: held while a background check runs, so commands started together start one.
//! - `notice.json`: left after a background update, for the next command at a terminal to say
//!   `quark updated itself: 0.2.0 -> 0.2.1.`

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cli;
use crate::config::{config_dir, write_private};
use crate::error::{CliError, Result, io_error};
use crate::output::Output;

/// The repository releases are published from, from the crate's own metadata.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The feed of the newest release: GitHub redirects `latest/download` to that release's file.
const FEED: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/releases/latest/download/latest.json"
);

/// The Homebrew formula's name, and so the name of its directory in a Cellar.
const FORMULA: &str = "quark";

/// How often ordinary commands may start a check.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// A lock this old was left by a check that died: a live one is done in minutes.
const LOCK_STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// The variable that hands the lock from the command that took it to the check it started.
const LOCK_VAR: &str = "QUARK_UPDATE_LOCK";

const FEED_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const BREW_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// A feed is a few hundred bytes; a page of HTML from a captive portal is not a feed.
const FEED_MAX_BYTES: u64 = 256 * 1024;
/// No release is anywhere near this; a feed that says so is wrong.
const ASSET_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// The version of the command that is running.
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("cargo's package version is a version")
}

/// The targets a release is built for. The release workflow's matrix and
/// `deploy/release/assemble.sh` list the same four; `tests/release.rs` holds them together.
pub const TARGETS: [&str; 4] = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-musl",
    "x86_64-unknown-linux-musl",
];

/// The target of the release that runs here, if one is published for this system.
pub fn target() -> Option<&'static str> {
    target_of(std::env::consts::OS, std::env::consts::ARCH)
}

fn target_of(os: &str, arch: &str) -> Option<&'static str> {
    let target = match (os, arch) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        // Linux releases are static builds against musl, which run on glibc systems as well.
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        _ => return None,
    };
    debug_assert!(TARGETS.contains(&target));
    Some(target)
}

/// `<config dir>/update`, where the files of this module live.
pub fn dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("update"))
}

// ---------------------------------------------------------------------------------------------
// The feed
// ---------------------------------------------------------------------------------------------

/// One release's tarball for one target.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub url: String,
    /// The tarball's SHA-256, in hex.
    pub sha256: String,
    /// The tarball's size in bytes.
    pub size: u64,
}

/// The newest release, as its `latest.json` describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Feed {
    pub version: Version,
    /// By target triple. Kept as it came: an entry this version cannot read, for a system it
    /// does not run on, must not stop it from reading its own.
    assets: BTreeMap<String, serde_json::Value>,
}

impl Feed {
    /// Reads a feed. The error says what is wrong with it, to end a sentence.
    pub fn parse(bytes: &[u8]) -> std::result::Result<Feed, String> {
        #[derive(Deserialize)]
        struct Raw {
            version: String,
            #[serde(default)]
            assets: BTreeMap<String, serde_json::Value>,
        }
        let raw: Raw = serde_json::from_slice(bytes).map_err(|e| {
            if e.is_data() {
                format!("it is not a release feed ({e})")
            } else {
                "it is not JSON".to_string()
            }
        })?;
        let version = Version::parse(&raw.version)
            .map_err(|_| format!("\"{}\" is not a version", raw.version))?;
        Ok(Feed {
            version,
            assets: raw.assets,
        })
    }

    /// The targets the feed has something for.
    pub fn targets(&self) -> impl Iterator<Item = &str> {
        self.assets.keys().map(String::as_str)
    }

    /// The tarball for a target, checked: an address, a whole SHA-256 and a sane size.
    pub fn asset(&self, target: &str) -> std::result::Result<Asset, String> {
        let raw = self
            .assets
            .get(target)
            .ok_or_else(|| format!("it has no download for {target}"))?;
        let asset: Asset = serde_json::from_value(raw.clone())
            .map_err(|e| format!("its entry for {target} is malformed ({e})"))?;
        let is_http = url::Url::parse(&asset.url)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some());
        if !is_http {
            return Err(format!("its address for {target} is not a web address"));
        }
        if asset.sha256.len() != 64 || !asset.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("its SHA-256 for {target} is not 64 hex digits"));
        }
        if asset.size == 0 || asset.size > ASSET_MAX_BYTES {
            return Err(format!(
                "its size for {target} ({} bytes) cannot be right",
                asset.size
            ));
        }
        Ok(asset)
    }
}

/// Where the feed is read from: GitHub's newest release, or `QUARK_UPDATE_FEED` (a mirror; the
/// tests' local server).
pub fn feed_url() -> String {
    std::env::var("QUARK_UPDATE_FEED")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| FEED.to_string())
}

/// An HTTP client for the feed and its downloads: short to connect, bounded in all, and held
/// to HTTPS, redirects included, unless the feed itself was given as plain HTTP.
fn http(feed_url: &str, timeout: Duration) -> Result<reqwest::blocking::Client> {
    crate::client::install_crypto();
    reqwest::blocking::Client::builder()
        .user_agent(crate::client::user_agent())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .https_only(!feed_url.starts_with("http://"))
        .build()
        .map_err(|e| CliError::local(format!("Could not set up the HTTP client: {e}.")))
}

/// Reads a response's body. `None`: it is longer than `max`, and was not read to its end.
fn body(mut res: reqwest::blocking::Response, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    // One byte past the limit is enough to know it is too long.
    res.by_ref().take(max + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= max).then_some(bytes))
}

/// The cause of a failed request, without reqwest's wrapping.
fn cause(e: &reqwest::Error) -> String {
    let mut source: &dyn std::error::Error = e;
    while let Some(next) = source.source() {
        source = next;
    }
    if e.is_timeout() {
        "it took too long".to_string()
    } else {
        source.to_string()
    }
}

/// Fetches and reads the feed.
pub fn fetch_feed(url: &str) -> Result<Feed> {
    let lost = |why: String| {
        CliError::unavailable(format!("Could not read the update feed at {url}: {why}."))
            .hint("Nothing was changed. Try again later.")
    };
    let res = http(url, FEED_TIMEOUT)?
        .get(url)
        .header("Accept", "application/json")
        .send()
        .map_err(|e| lost(cause(&e)))?;
    if !res.status().is_success() {
        return Err(lost(format!("it answered {}", res.status())));
    }
    let bytes = body(res, FEED_MAX_BYTES)
        .map_err(|e| lost(e.to_string()))?
        .ok_or_else(|| lost(format!("it is longer than {FEED_MAX_BYTES} bytes")))?;
    Feed::parse(&bytes).map_err(lost)
}

// ---------------------------------------------------------------------------------------------
// How this copy was installed
// ---------------------------------------------------------------------------------------------

/// How a copy of the command got where it is, which decides how it is updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// By Homebrew: it lives in a Cellar. `prefix` is that Homebrew's prefix.
    Homebrew { prefix: PathBuf },
    /// A release's executable, unpacked somewhere by hand or by a script.
    Standalone,
    /// Built by cargo on this machine.
    Source(Built),
}

/// The two places cargo leaves an executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Built {
    /// `cargo install`: cargo's install directory, with its record of what it put there.
    Installed,
    /// A build directory: `target/release` and the like.
    Tree,
}

impl Install {
    /// Tells how a copy was installed from where its executable is. `exe` is the canonical
    /// path, symbolic links resolved: Homebrew's `bin/quark` is a link into its Cellar.
    ///
    /// The path alone decides Homebrew. A build from source is recognised by what cargo keeps
    /// beside its output, not by a directory's name: a target directory can be anywhere
    /// (`CARGO_TARGET_DIR`), and people keep release binaries in `~/.cargo/bin` too. Everything
    /// else is a release binary someone unpacked.
    pub fn detect(exe: &Path) -> Install {
        // <prefix>/Cellar/quark/<version>/bin/quark
        for dir in exe.ancestors().skip(1) {
            let in_cellar = dir.file_name() == Some(OsStr::new(FORMULA))
                && dir.parent().and_then(Path::file_name) == Some(OsStr::new("Cellar"));
            if in_cellar && let Some(prefix) = dir.parent().and_then(Path::parent) {
                return Install::Homebrew {
                    prefix: prefix.to_path_buf(),
                };
            }
        }
        let Some(dir) = exe.parent() else {
            return Install::Standalone;
        };
        // Cargo holds `.cargo-lock` in every directory it builds into (target/debug,
        // target/release, target/<triple>/release); test executables sit one level below.
        let cargo_builds_here = |d: &Path| d.join(".cargo-lock").exists();
        if cargo_builds_here(dir) || dir.parent().is_some_and(cargo_builds_here) {
            return Install::Source(Built::Tree);
        }
        // A build directory whose lock was cleaned away still has its shape.
        let named = |d: &Path, names: &[&str]| {
            d.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|n| names.contains(&n))
        };
        if named(dir, &["debug", "release"])
            && dir
                .ancestors()
                .skip(1)
                .take(2)
                .any(|d| named(d, &["target"]))
        {
            return Install::Source(Built::Tree);
        }
        // `cargo install` puts executables in <root>/bin and lists them in <root>/.crates.toml
        // under their package, as `"quark-cli 0.2.0 (git+https://...)" = ["quark"]`.
        if named(dir, &["bin"])
            && let Some(root) = dir.parent()
            && std::fs::read_to_string(root.join(".crates.toml"))
                .is_ok_and(|records| records.contains(concat!("\"", env!("CARGO_PKG_NAME"), " ")))
        {
            return Install::Source(Built::Installed);
        }
        Install::Standalone
    }

    /// The word for it in JSON output.
    pub fn method(&self) -> &'static str {
        match self {
            Install::Homebrew { .. } => "homebrew",
            Install::Standalone => "standalone",
            Install::Source(_) => "source",
        }
    }

    /// The same for people, to follow "installed".
    pub fn words(&self) -> &'static str {
        match self {
            Install::Homebrew { .. } => "with Homebrew",
            Install::Standalone => "as a release binary",
            Install::Source(Built::Installed) => "from source, with cargo install",
            Install::Source(Built::Tree) => "from source, in a build directory",
        }
    }
}

/// The copy of the command that is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    /// The executable, symbolic links resolved.
    pub exe: PathBuf,
    pub install: Install,
}

impl Running {
    pub fn find() -> Result<Running> {
        let exe = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .map_err(|e| {
                CliError::local(format!(
                    "Could not tell where this quark is installed: {e}."
                ))
            })?;
        Ok(Running {
            install: Install::detect(&exe),
            exe,
        })
    }

    fn dir(&self) -> &Path {
        self.exe.parent().unwrap_or_else(|| Path::new("."))
    }

    /// Why this copy cannot update itself, to end a sentence; `None` when it can.
    pub fn cannot_update(&self) -> Option<String> {
        if !cfg!(unix) {
            return Some("quark does not update itself on this system".into());
        }
        match &self.install {
            Install::Source(Built::Tree) => Some("this copy was built from source".into()),
            Install::Source(Built::Installed) => {
                Some("this copy was installed with cargo install".into())
            }
            Install::Homebrew { prefix } => {
                let brew = brew_path(prefix);
                (!brew.exists()).then(|| format!("Homebrew's brew is not at {}", brew.display()))
            }
            Install::Standalone if target().is_none() => Some(format!(
                "no release is published for {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            )),
            Install::Standalone => (!writable(self.dir()))
                .then(|| format!("{} cannot be written to by this user", self.dir().display())),
        }
    }

    /// The error for a newer version this copy will not install by itself: what to do instead.
    fn by_hand(&self, feed: &Feed) -> CliError {
        let latest = &feed.version;
        let exe = self.exe.display();
        let from_source = format!("cargo install --locked --git {REPOSITORY} quark-cli");
        let (message, hint) = match &self.install {
            Install::Source(Built::Tree) => (
                format!(
                    "quark {latest} is out, but this copy ({exe}) is a build from source, which quark does not replace."
                ),
                "Build the new version where this one was built: git pull, then cargo build --release -p quark-cli.".to_string(),
            ),
            Install::Source(Built::Installed) => (
                format!(
                    "quark {latest} is out, but this copy ({exe}) was installed with cargo install, which quark does not replace."
                ),
                format!("Run: {from_source}"),
            ),
            Install::Homebrew { prefix } => (
                format!(
                    "quark {latest} is out, but Homebrew's brew is not at {}.",
                    brew_path(prefix).display()
                ),
                format!(
                    "Run: brew update && brew upgrade {}",
                    installed_formula(prefix)
                ),
            ),
            Install::Standalone => match target().map(|t| (t, feed.asset(t))) {
                Some((_, Ok(asset))) => (
                    format!(
                        "quark {latest} is out, but {} cannot be written to by this user, so this copy was not replaced.",
                        self.dir().display()
                    ),
                    format!(
                        "Replace it yourself: curl -fsSL {} | sudo tar -xzf - -C {} quark",
                        asset.url,
                        self.dir().display()
                    ),
                ),
                _ => (
                    format!(
                        "quark {latest} is out, but no release is published for {}/{}.",
                        std::env::consts::OS,
                        std::env::consts::ARCH
                    ),
                    format!("Build it from source: {from_source}"),
                ),
            },
        };
        CliError::client("not_updated", quark_model::exit::FAILED, message).hint(hint)
    }
}

/// True when this user can put a file into `dir`, which is what replacing the executable takes.
/// Asked by trying: permission bits do not know about read-only volumes or access lists.
fn writable(dir: &Path) -> bool {
    tempfile::Builder::new()
        .prefix(".quark-update-")
        .tempfile_in(dir)
        .is_ok()
}

// ---------------------------------------------------------------------------------------------
// The setting, the switches and the record of the last check
// ---------------------------------------------------------------------------------------------

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let body = serde_json::to_vec_pretty(value)
        .map_err(|e| CliError::local(format!("Could not encode {}: {e}.", path.display())))?;
    write_private(path, &body)
}

/// What `quark update --auto` saved. It is a file of its own rather than a key of `config.json`,
/// which older versions rewrite without the keys they do not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub auto: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { auto: true }
    }
}

impl Settings {
    /// The saved setting; on, when nothing was saved or the file cannot be read.
    pub fn load(dir: &Path) -> Settings {
        read_json(&dir.join("settings.json")).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        write_json(&dir.join("settings.json"), self)
    }
}

/// What the environment says about automatic updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Switches {
    /// `QUARK_NO_UPDATE` is set.
    pub no_update: bool,
    /// `CI` is set: a build machine wants the version it installed.
    pub ci: bool,
    /// `HOMEBREW_NO_AUTO_UPDATE` is set: Homebrew's own switch, which a Homebrew copy honours.
    pub brew_no_auto_update: bool,
}

impl Switches {
    pub fn from_env() -> Switches {
        // Set means set to something: `VAR=` and `VAR=0` are how people say no.
        let set = |var: &str| {
            std::env::var_os(var).is_some_and(|v| !v.is_empty() && v != "0" && v != "false")
        };
        Switches {
            no_update: set("QUARK_NO_UPDATE"),
            ci: set("CI"),
            brew_no_auto_update: set("HOMEBREW_NO_AUTO_UPDATE"),
        }
    }

    /// The variable that turns automatic updates off whatever the copy, if one does.
    fn off(&self) -> Option<&'static str> {
        if self.no_update {
            Some("QUARK_NO_UPDATE is set")
        } else if self.ci {
            Some("CI is set")
        } else {
            None
        }
    }
}

/// Whether this copy updates itself without being asked, and if not, why not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Auto {
    /// Automatic updates happen for this copy, here and now.
    pub enabled: bool,
    /// What `quark update --auto` saved; on, when nothing was.
    pub setting: bool,
    /// Why not, when they do not.
    pub reason: Option<String>,
}

impl Auto {
    /// The off switches, cheapest first: the environment, the saved setting, then what the
    /// copy can do. `quark update` by hand ignores all of them but the last.
    pub fn decide(switches: Switches, settings: Settings, running: &Running) -> Auto {
        let reason = switches
            .off()
            .map(str::to_string)
            .or_else(|| {
                (!settings.auto).then(|| "turned off with quark update --auto off".to_string())
            })
            .or_else(|| running.cannot_update())
            .or_else(|| {
                (matches!(running.install, Install::Homebrew { .. })
                    && switches.brew_no_auto_update)
                    .then(|| "HOMEBREW_NO_AUTO_UPDATE is set".to_string())
            });
        Auto {
            enabled: reason.is_none(),
            setting: settings.auto,
            reason,
        }
    }
}

/// Whether the copy that is running updates itself, for the commands that report it.
pub fn auto() -> Result<Auto> {
    Ok(Auto::decide(
        Switches::from_env(),
        Settings::load(&dir()?),
        &Running::find()?,
    ))
}

/// What came of reading the feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The feed named nothing newer than this copy.
    Current,
    /// This copy was replaced by the newer version.
    Updated,
    /// A newer version is out and was not installed.
    Available,
    /// The feed could not be read, or the update did not go through.
    Failed,
}

/// The record of the last check, by a background check or by `quark update`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// When a command last started the automatic check. A look by hand leaves it alone.
    pub checked_at: Option<DateTime<Utc>>,
    /// The newest version it named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// Why, when the outcome is `available` or `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl State {
    pub fn load(dir: &Path) -> State {
        read_json(&dir.join("state.json")).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        write_json(&dir.join("state.json"), self)
    }

    /// True when the automatic check has not run for a day, or ever. A time in the future is a
    /// clock that was wrong, not a reason to stop checking.
    pub fn due(&self, now: DateTime<Utc>) -> bool {
        match self.checked_at {
            Some(at) => {
                let age = now.signed_duration_since(at);
                age < chrono::Duration::zero() || age.to_std().is_ok_and(|age| age >= CHECK_EVERY)
            }
            None => true,
        }
    }

    /// The version the last check saw, when it is newer than the one running.
    pub fn newer(&self) -> Option<Version> {
        let latest = Version::parse(self.latest.as_deref()?).ok()?;
        (latest > current_version()).then_some(latest)
    }
}

/// The newer version the last check knew of, for `quark version` and `quark doctor`. Reads a
/// file; asks no one.
pub fn known_newer() -> Option<Version> {
    State::load(&dir().ok()?).newer()
}

/// Writes down how a check ended, by hand or in the background. The time stays as it was: it
/// is the automatic check's, and `quark update --check` must not put the next one off. A check
/// that could not read the feed keeps the newest version an earlier one saw.
fn record(dir: &Path, latest: Option<&Version>, outcome: Outcome, detail: Option<String>) {
    let before = State::load(dir);
    let _ = State {
        checked_at: before.checked_at,
        latest: latest.map(Version::to_string).or(before.latest),
        outcome: Some(outcome),
        detail,
    }
    .save(dir);
}

// ---------------------------------------------------------------------------------------------
// The lock of the background check
// ---------------------------------------------------------------------------------------------

/// The lock a background check runs under. The command that decides to start a check creates
/// the file, so of several commands started together exactly one starts a check; the check
/// removes it when it is done. The file holds a token only the two of them know, so neither
/// can mistake another check's lock for its own.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
    token: String,
}

impl Lock {
    fn path(dir: &Path) -> PathBuf {
        dir.join("lock")
    }

    /// Takes the lock, or returns `None` while a check holds it. A lock older than
    /// [`LOCK_STALE_AFTER`] belonged to a check that never finished, and is taken over.
    pub fn take(dir: &Path) -> Option<Lock> {
        std::fs::create_dir_all(dir).ok()?;
        let path = Lock::path(dir);
        let token = format!("{:032x}", rand::random::<u128>());
        for attempt in 0..2 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    file.write_all(token.as_bytes()).ok()?;
                    return Some(Lock { path, token });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    let age = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|at| SystemTime::now().duration_since(at).ok());
                    if age.is_none_or(|age| age < LOCK_STALE_AFTER) {
                        return None;
                    }
                    let _ = std::fs::remove_file(&path);
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// The lock a command took for the check it started, if the file still says so.
    pub fn adopt(dir: &Path, token: &str) -> Option<Lock> {
        let lock = Lock {
            path: Lock::path(dir),
            token: token.to_string(),
        };
        (!token.is_empty() && lock.held()).then_some(lock)
    }

    fn held(&self) -> bool {
        std::fs::read_to_string(&self.path).is_ok_and(|t| t == self.token)
    }

    /// Lets go, unless the lock was taken over in the meantime: then it is someone else's.
    pub fn release(self) {
        if self.held() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Running other programs
// ---------------------------------------------------------------------------------------------

/// Runs a program to its end or to `limit`, whichever comes first. `None`: it was stopped.
fn run_for(cmd: &mut Command, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What an executable answers to `--version`, as a version: `quark 0.2.1` is `0.2.1`. `None`
/// when it does not run, does not answer in time, or answers something else.
fn version_of(exe: &Path) -> Option<Version> {
    let mut child = Command::new(exe)
        .arg("--version")
        // Whatever it is, it must not start a check of its own.
        .env("QUARK_NO_UPDATE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait().ok()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let mut out = String::new();
    // One short line, well within what a pipe holds, so reading after the exit cannot block.
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    if !status.success() {
        return None;
    }
    Version::parse(out.trim().strip_prefix("quark ")?).ok()
}

// ---------------------------------------------------------------------------------------------
// Updating a release binary in place
// ---------------------------------------------------------------------------------------------

/// The error for a download that is not what the feed promised. Nothing has been replaced.
fn refused(what: String) -> CliError {
    CliError::client("update_refused", quark_model::exit::FAILED, what)
        .hint("Nothing was changed. Try again; if it keeps happening, install the release by hand.")
}

/// Downloads an asset and checks it against the feed: the exact size, then the SHA-256.
fn download(asset: &Asset, feed_url: &str) -> Result<Vec<u8>> {
    let lost = |why: String| {
        CliError::unavailable(format!("Could not download {}: {why}.", asset.url))
            .hint("Nothing was changed. Try again later.")
    };
    if feed_url.starts_with("https://") && !asset.url.starts_with("https://") {
        return Err(refused(format!(
            "The update feed points at {}, which is not an HTTPS address.",
            asset.url
        )));
    }
    let res = http(feed_url, DOWNLOAD_TIMEOUT)?
        .get(&asset.url)
        .send()
        .map_err(|e| lost(cause(&e)))?;
    if !res.status().is_success() {
        return Err(lost(format!("it answered {}", res.status())));
    }
    let wrong_size = |got: String| {
        refused(format!(
            "The download of {} is {got}, and the release says {} bytes.",
            asset.url, asset.size
        ))
    };
    if let Some(length) = res.content_length()
        && length != asset.size
    {
        return Err(wrong_size(format!("{length} bytes")));
    }
    let bytes = body(res, asset.size)
        .map_err(|e| lost(e.to_string()))?
        .ok_or_else(|| wrong_size(format!("more than {} bytes", asset.size)))?;
    if bytes.len() as u64 != asset.size {
        return Err(wrong_size(format!("{} bytes", bytes.len())));
    }
    let sum = hex::encode(Sha256::digest(&bytes));
    if !sum.eq_ignore_ascii_case(&asset.sha256) {
        return Err(refused(format!(
            "The download of {} has SHA-256 {sum}, and the release says {}.",
            asset.url, asset.sha256
        )));
    }
    Ok(bytes)
}

/// Takes the `quark` executable out of a release tarball into a new file in `dir`, which is
/// removed again unless it is kept. Nothing else of the archive is written anywhere.
fn unpack(tarball: &[u8], dir: &Path, mode_of: &Path) -> Result<tempfile::TempPath> {
    let broken = |why: String| refused(format!("The release's archive cannot be used: {why}."));
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tarball));
    let entries = archive.entries().map_err(|e| broken(e.to_string()))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| broken(e.to_string()))?;
        let is_quark = entry.header().entry_type().is_file()
            && entry
                .path()
                .is_ok_and(|p| p.file_name() == Some(OsStr::new("quark")));
        if !is_quark {
            continue;
        }
        let mut file = tempfile::Builder::new()
            .prefix(".quark-update-")
            .tempfile_in(dir)
            .map_err(|e| io_error("write to", dir, e))?;
        // The size in the header is the archive's own claim; the copy stops at the limit.
        std::io::copy(&mut entry.by_ref().take(ASSET_MAX_BYTES), &mut file)
            .map_err(|e| broken(e.to_string()))?;
        file.as_file()
            .sync_all()
            .map_err(|e| io_error("write", file.path(), e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // The mode of the executable it replaces, which is at least executable.
            let mode = std::fs::metadata(mode_of)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o755)
                | 0o100;
            std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(mode))
                .map_err(|e| io_error("make executable", file.path(), e))?;
        }
        #[cfg(not(unix))]
        let _ = mode_of;
        // Closed before it is run: an executable still open for writing cannot be executed.
        return Ok(file.into_temp_path());
    }
    Err(broken("there is no quark in it".to_string()))
}

/// Puts the release's executable in place of this one.
///
/// The new file is written beside the old one and renamed over it, so there is no moment with
/// half an executable or none, and a copy that is running keeps the file it started from.
/// Before the rename the new file must say it is the version the feed named: an archive for
/// another system, or one that does not start here, is refused while the old copy still works.
fn replace(running: &Running, feed: &Feed, feed_url: &str) -> Result<()> {
    let target = target().ok_or_else(|| running.by_hand(feed))?;
    let asset = feed.asset(target).map_err(|why| {
        CliError::unavailable(format!(
            "The update feed at {feed_url} cannot be used: {why}."
        ))
        .hint("Nothing was changed. Try again later.")
    })?;
    let tarball = download(&asset, feed_url)?;
    let new = unpack(&tarball, running.dir(), &running.exe)?;
    match version_of(&new) {
        Some(v) if v == feed.version => {}
        Some(v) => {
            return Err(refused(format!(
                "The release for {target} says it is quark {v}, not {}.",
                feed.version
            )));
        }
        None => {
            return Err(refused(format!(
                "The release for {target} does not run on this machine."
            )));
        }
    }
    new.persist(&running.exe)
        .map_err(|e| io_error("replace", &running.exe, e.error))
}

// ---------------------------------------------------------------------------------------------
// Updating through Homebrew
// ---------------------------------------------------------------------------------------------

/// The formula's full name, `user/tap/formula`, from the repository: `breezyindustries/quark` on
/// GitHub is the tap `breezyindustries/quark` (the repository `homebrew-quark`) and its formula
/// `quark`.
pub fn formula() -> String {
    let owner = REPOSITORY
        .trim_end_matches('/')
        .rsplit('/')
        .nth(1)
        .unwrap_or("breezyindustries");
    format!("{owner}/{FORMULA}/{FORMULA}")
}

/// The part of the receipt Homebrew keeps in a keg (`INSTALL_RECEIPT.json`) that says which tap
/// the formula came from.
#[derive(Deserialize)]
struct Receipt {
    source: ReceiptSource,
}

#[derive(Deserialize)]
struct ReceiptSource {
    tap: String,
}

/// The full name of the formula the copy in `prefix` was installed from.
///
/// That is not always [`formula`]: a tap keeps the name it was added under when its repository
/// moves to another owner. Homebrew refuses a full name whose tap it does not have, so a copy
/// asks for the one it came from, and GitHub's redirect keeps that tap up to date.
fn installed_formula(prefix: &Path) -> String {
    let receipt = prefix
        .join("opt")
        .join(FORMULA)
        .join("INSTALL_RECEIPT.json");
    read_json::<Receipt>(&receipt)
        .map(|receipt| receipt.source.tap)
        .filter(|tap| is_tap(tap))
        .map_or_else(formula, |tap| format!("{tap}/{FORMULA}"))
}

/// True for a tap's name, `user/tap`, and for nothing `brew` could read as an option or a path.
fn is_tap(name: &str) -> bool {
    let word = |w: &str| {
        w.starts_with(|c: char| c.is_ascii_alphanumeric())
            && w.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    name.split_once('/')
        .is_some_and(|(user, tap)| word(user) && word(tap))
}

/// The `brew` of the Homebrew a Cellar belongs to. Never the one on `PATH`: that can be a
/// second Homebrew, which does not know this installation.
fn brew_path(prefix: &Path) -> PathBuf {
    prefix.join("bin").join("brew")
}

/// One `brew` command. For a background check it is silent; by hand its progress goes to
/// stderr, since stdout is this command's own.
fn brew(prefix: &Path, args: &[&str], quiet: bool) -> Command {
    let mut cmd = Command::new(brew_path(prefix));
    cmd.args(args)
        // Ask mode stops for an answer only at a terminal and only when other packages would
        // change, but nothing here may ever wait for one.
        .env("HOMEBREW_NO_ASK", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1")
        // A tap is a git checkout: a fetch must fail rather than ask for a password.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    if quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    } else {
        cmd.stdout(std::io::stderr());
    }
    cmd
}

/// Updates a Homebrew installation the way a person would, and returns the version Homebrew
/// has installed afterwards.
///
/// It takes two commands. The formula lives in a tap, a git checkout that only `brew update`
/// moves forward: `brew upgrade` installs whatever the checkout already has. Homebrew does
/// update by itself before an upgrade, but only if its last fetch is older than
/// `HOMEBREW_AUTO_UPDATE_SECS` (five minutes when the name carries its tap, a day otherwise)
/// and never under `HOMEBREW_NO_AUTO_UPDATE`. No command refreshes a single tap. So the supported
/// way to be sure the tap is current, on every Homebrew, is to ask for the update outright; the
/// upgrade then runs with `HOMEBREW_NO_AUTO_UPDATE` so nothing is fetched twice.
///
/// The formula is always named in full, `user/tap/formula`. Since Homebrew 6 a tap that is not
/// Homebrew's own must be trusted before its formulae load, and a full name is what trusts that
/// one formula and nothing else of the tap.
///
/// The tap fetches a release's formula by itself, within the hour, so the upgrade can find
/// nothing newer than what is installed. That is not a failure of the command; the caller sees
/// it in the version returned.
fn brew_upgrade(prefix: &Path, quiet: bool) -> Result<Version> {
    let name = installed_formula(prefix);
    let failed = |what: &str, why: String| {
        CliError::local(format!("Homebrew could not {what}: {why}.")).hint(format!(
            "Run it yourself to see why: brew update && brew upgrade {name}"
        ))
    };
    let run = |what: &str, cmd: &mut Command| match run_for(cmd, BREW_TIMEOUT) {
        Ok(Some(status)) if status.success() => Ok(()),
        Ok(Some(status)) => Err(failed(what, format!("brew ended with {status}"))),
        Ok(None) => Err(failed(what, "it took too long and was stopped".to_string())),
        Err(e) => Err(failed(
            what,
            format!("{} did not start ({e})", brew_path(prefix).display()),
        )),
    };
    run(
        "update itself and its taps",
        &mut brew(prefix, &["update"], quiet),
    )?;
    run(
        "upgrade quark",
        brew(prefix, &["upgrade", &name], quiet).env("HOMEBREW_NO_AUTO_UPDATE", "1"),
    )?;
    // `opt/<formula>` is Homebrew's link to the installed version, linked into `bin` or not.
    let installed = prefix.join("opt").join(FORMULA).join("bin").join("quark");
    version_of(&installed).ok_or_else(|| {
        failed(
            "upgrade quark",
            format!("{} does not run afterwards", installed.display()),
        )
    })
}

// ---------------------------------------------------------------------------------------------
// One update, by hand or in the background
// ---------------------------------------------------------------------------------------------

/// How an update ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    /// The feed names nothing newer.
    Current,
    /// This copy is now `to`.
    Updated { from: Version, to: Version },
}

/// Installs the feed's version if it is newer than the running one, the way this copy was
/// installed. Never to an older or the same version, whatever a feed says.
pub fn install(running: &Running, feed: &Feed, feed_url: &str, quiet: bool) -> Result<Done> {
    let from = current_version();
    if feed.version <= from {
        return Ok(Done::Current);
    }
    if running.cannot_update().is_some() {
        return Err(running.by_hand(feed));
    }
    match &running.install {
        Install::Homebrew { prefix } => {
            let to = brew_upgrade(prefix, quiet)?;
            if to <= from {
                return Err(CliError::unavailable(format!(
                    "quark {} is out, but Homebrew still has {to}: its tap follows a release within the hour.",
                    feed.version
                ))
                .hint("Try again later."));
            }
            Ok(Done::Updated { from, to })
        }
        Install::Standalone => {
            replace(running, feed, feed_url)?;
            Ok(Done::Updated {
                from,
                to: feed.version.clone(),
            })
        }
        Install::Source(_) => Err(running.by_hand(feed)),
    }
}

/// Reads the feed and writes down what it said, for `quark update --check` and `quark update`.
pub fn check(url: &str) -> Result<Feed> {
    let dir = dir()?;
    match fetch_feed(url) {
        Ok(feed) => {
            let outcome = if feed.version > current_version() {
                Outcome::Available
            } else {
                Outcome::Current
            };
            record(&dir, Some(&feed.version), outcome, None);
            Ok(feed)
        }
        Err(e) => {
            record(&dir, None, Outcome::Failed, Some(e.message.clone()));
            Err(e)
        }
    }
}

/// Writes down how an update by hand ended. A notice left by an earlier background update is
/// out of date once the person has updated themselves.
pub fn finish(feed: &Feed, done: &Result<Done>) {
    let Ok(dir) = dir() else { return };
    match done {
        Ok(Done::Current) => record(&dir, Some(&feed.version), Outcome::Current, None),
        Ok(Done::Updated { .. }) => {
            record(&dir, Some(&feed.version), Outcome::Updated, None);
            let _ = std::fs::remove_file(dir.join("notice.json"));
        }
        Err(e) => {
            let outcome = if e.code == "not_updated" || e.code == "unavailable" {
                Outcome::Available
            } else {
                Outcome::Failed
            };
            record(&dir, Some(&feed.version), outcome, Some(e.message.clone()));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The notice a background update leaves
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Notice {
    from: String,
    to: String,
}

/// Leaves word of a background update. Two updates before anyone has read the first become one
/// notice, from the version the person last saw.
fn leave_notice(dir: &Path, from: &Version, to: &Version) {
    let path = dir.join("notice.json");
    let from = read_json::<Notice>(&path)
        .map(|unread| unread.from)
        .unwrap_or_else(|| from.to_string());
    let _ = write_json(
        &path,
        &Notice {
            from,
            to: to.to_string(),
        },
    );
}

/// Says `quark updated itself: 0.2.0 -> 0.2.1.` once, to a person: on stderr, and only when
/// stderr is a terminal. Anywhere else the notice waits for one.
fn announce(out: &Output) {
    if !out.stderr_tty {
        return;
    }
    let Ok(dir) = dir() else { return };
    let path = dir.join("notice.json");
    if !path.exists() {
        return;
    }
    let running = current_version();
    let notice = read_json::<Notice>(&path);
    match notice
        .as_ref()
        .and_then(|n| Version::parse(&n.to).ok())
        .map(|to| to.cmp(&running))
    {
        Some(std::cmp::Ordering::Equal) => {}
        // About a newer version than this one: another copy was updated, and it will say so.
        Some(std::cmp::Ordering::Greater) => return,
        // About a version this copy has left behind, or not a notice at all.
        _ => {
            let _ = std::fs::remove_file(&path);
            return;
        }
    }
    // Claimed by renaming, so of two commands started together only one says it.
    let claimed = dir.join(format!("notice.{}.json", std::process::id()));
    if std::fs::rename(&path, &claimed).is_err() {
        return;
    }
    let _ = std::fs::remove_file(&claimed);
    if let Some(notice) = notice {
        eprintln!("quark updated itself: {} -> {}.", notice.from, notice.to);
    }
}

// ---------------------------------------------------------------------------------------------
// The background check
// ---------------------------------------------------------------------------------------------

/// Commands that are about the command itself. Installers and shell startup files run them
/// (Homebrew generates completions with `quark completion`), so they neither start a check nor
/// use up a notice.
fn ordinary(command: &cli::Command) -> bool {
    !matches!(
        command,
        cli::Command::Update(_) | cli::Command::Completion(_) | cli::Command::Version(_)
    )
}

/// Called once per command, before it runs: says what a background update did, and starts
/// today's check if there has not been one. Costs a few file reads; never waits, never fails.
pub fn before_command(command: &cli::Command, out: &Output) {
    if !ordinary(command) {
        return;
    }
    announce(out);
    let _ = start_check();
}

/// Starts the background check if one is due and nothing turns it off. Every `None` is a
/// reason not to, and none of them is worth a word to the person waiting for their command.
fn start_check() -> Option<()> {
    let switches = Switches::from_env();
    if switches.off().is_some() {
        return None;
    }
    let dir = dir().ok()?;
    if !State::load(&dir).due(Utc::now()) {
        return None;
    }
    let running = Running::find().ok()?;
    if !Auto::decide(switches, Settings::load(&dir), &running).enabled {
        return None;
    }
    let lock = Lock::take(&dir)?;
    // Looked at again now that the lock is held: a check that ran to its end between the first
    // look and the lock has written its time down, and one a day is the rule.
    if !State::load(&dir).due(Utc::now()) || spawn_detached(&running.exe, &lock.token).is_err() {
        lock.release();
    }
    Some(())
}

/// Starts `quark update --background` with nothing connecting it to this command: no stdin,
/// stdout or stderr, a session of its own, and the root as its directory. So it has no terminal
/// to write to, is not stopped by Ctrl-C here, outlives this command, and does not keep the
/// directory the command was run in busy.
#[cfg(unix)]
fn spawn_detached(exe: &Path, token: &str) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    // Away from this directory, a relative QUARK_CONFIG_DIR would name another place.
    let config = std::path::absolute(config_dir().map_err(std::io::Error::other)?)?;
    let mut cmd = Command::new(exe);
    cmd.args(["update", "--background"])
        .env(LOCK_VAR, token)
        .env("QUARK_CONFIG_DIR", config)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: the closure runs in the child between fork and exec. It calls only setsid, which
    // is async-signal-safe, allocates nothing and touches no state of this process.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    // Nothing waits for the check. A command that outlives it (a followed log) collects it
    // here, so it does not stay in the process table; one that ends first leaves that to init.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(not(unix))]
fn spawn_detached(_exe: &Path, _token: &str) -> std::io::Result<()> {
    Err(std::io::Error::other("not supported on this system"))
}

/// The background check: `quark update --background`, started by [`before_command`]. Reads the
/// feed and updates if it names a newer version. It prints nothing, whatever happens: what it
/// did is in `state.json`, and a notice waits for the next command at a terminal.
pub fn run_background() -> i32 {
    let Ok(dir) = dir() else { return 0 };
    // Only the check a command started, under the lock it took: run by hand, this does nothing.
    let Some(lock) = std::env::var(LOCK_VAR)
        .ok()
        .and_then(|token| Lock::adopt(&dir, &token))
    else {
        return 0;
    };
    background_check(&dir);
    lock.release();
    0
}

fn background_check(dir: &Path) {
    // Written down before anything else: a check that was started is today's check, whether it
    // dies half way or finds that it has nothing to do.
    let _ = State {
        checked_at: Some(Utc::now()),
        ..State::load(dir)
    }
    .save(dir);
    let Ok(running) = Running::find() else { return };
    if !Auto::decide(Switches::from_env(), Settings::load(dir), &running).enabled {
        return;
    }
    let url = feed_url();
    let feed = match fetch_feed(&url) {
        Ok(feed) => feed,
        Err(e) => return record(dir, None, Outcome::Failed, Some(e.message)),
    };
    match install(&running, &feed, &url, true) {
        Ok(Done::Current) => record(dir, Some(&feed.version), Outcome::Current, None),
        Ok(Done::Updated { from, to }) => {
            record(dir, Some(&feed.version), Outcome::Updated, None);
            leave_notice(dir, &from, &to);
        }
        Err(e) => {
            let outcome = if e.code == "unavailable" || e.code == "not_updated" {
                Outcome::Available
            } else {
                Outcome::Failed
            };
            record(dir, Some(&feed.version), outcome, Some(e.message));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(json: &str) -> std::result::Result<Feed, String> {
        Feed::parse(json.as_bytes())
    }

    const SUM: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn good() -> String {
        format!(
            r#"{{"version": "0.2.1", "assets": {{
                "aarch64-apple-darwin": {{"url": "https://example.com/quark-0.2.1-aarch64-apple-darwin.tar.gz", "sha256": "{SUM}", "size": 4096}},
                "x86_64-unknown-linux-musl": {{"url": "https://example.com/quark-0.2.1-x86_64-unknown-linux-musl.tar.gz", "sha256": "{}", "size": 8192}}
            }}}}"#,
            SUM.to_uppercase()
        )
    }

    #[test]
    fn reads_a_feed() {
        let f = feed(&good()).unwrap();
        assert_eq!(f.version, Version::new(0, 2, 1));
        let a = f.asset("aarch64-apple-darwin").unwrap();
        assert_eq!(
            a,
            Asset {
                url: "https://example.com/quark-0.2.1-aarch64-apple-darwin.tar.gz".into(),
                sha256: SUM.into(),
                size: 4096,
            }
        );
        assert_eq!(f.asset("x86_64-unknown-linux-musl").unwrap().size, 8192);
        assert_eq!(
            f.asset("riscv64gc-unknown-linux-gnu").unwrap_err(),
            "it has no download for riscv64gc-unknown-linux-gnu"
        );
    }

    #[test]
    fn a_feed_may_say_more_than_this_version_understands() {
        // New keys, and a target whose entry has a shape of its own, do not get in the way.
        let f = feed(&format!(
            r#"{{"version": "1.4.0", "notes": "https://example.com/notes", "minimum": "0.2.0",
                "assets": {{
                  "aarch64-apple-darwin": {{"url": "https://example.com/q.tar.gz", "sha256": "{SUM}", "size": 1, "signature": "abc"}},
                  "wasm32-wasip2": ["something", "else"]
                }}}}"#
        ))
        .unwrap();
        assert_eq!(f.version, Version::new(1, 4, 0));
        assert!(f.asset("aarch64-apple-darwin").is_ok());
        assert!(f.asset("wasm32-wasip2").unwrap_err().contains("malformed"));
    }

    #[test]
    fn refuses_what_is_not_a_feed() {
        for (bad, why) in [
            ("", "it is not JSON"),
            (
                "<!DOCTYPE html><html>Sign in to the network</html>",
                "it is not JSON",
            ),
            ("{\"version\": \"0.2.1\"", "it is not JSON"),
            ("[]", "it is not a release feed"),
            ("{\"assets\": {}}", "it is not a release feed"),
            ("{\"version\": 2}", "it is not a release feed"),
            (
                "{\"version\": \"0.2.1\", \"assets\": []}",
                "it is not a release feed",
            ),
            ("{\"version\": \"latest\"}", "\"latest\" is not a version"),
            ("{\"version\": \"v0.2.1\"}", "\"v0.2.1\" is not a version"),
            ("{\"version\": \"0.2\"}", "\"0.2\" is not a version"),
            ("{\"version\": \"\"}", "\"\" is not a version"),
        ] {
            let got = feed(bad).unwrap_err();
            assert!(got.starts_with(why), "{bad:?}: {got}");
        }
    }

    #[test]
    fn refuses_an_asset_that_cannot_be_checked() {
        let with = |entry: &str| {
            feed(&format!(
                r#"{{"version": "0.2.1", "assets": {{"t": {entry}}}}}"#
            ))
            .unwrap()
            .asset("t")
        };
        let ok = with(&format!(
            r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{SUM}", "size": 10}}"#
        ));
        assert!(ok.is_ok(), "{ok:?}");
        for (entry, why) in [
            (
                format!(r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{SUM}"}}"#),
                "malformed",
            ),
            (
                format!(
                    r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{SUM}", "size": "10"}}"#
                ),
                "malformed",
            ),
            (
                format!(
                    r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{SUM}", "size": -1}}"#
                ),
                "malformed",
            ),
            (
                format!(
                    r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{SUM}", "size": 0}}"#
                ),
                "cannot be right",
            ),
            (
                format!(
                    r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{SUM}", "size": {}}}"#,
                    ASSET_MAX_BYTES + 1
                ),
                "cannot be right",
            ),
            (
                format!(
                    r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{}", "size": 10}}"#,
                    &SUM[..63]
                ),
                "not 64 hex digits",
            ),
            (
                format!(
                    r#"{{"url": "https://example.com/q.tar.gz", "sha256": "{}z", "size": 10}}"#,
                    &SUM[..63]
                ),
                "not 64 hex digits",
            ),
            (
                format!(
                    r#"{{"url": "ftp://example.com/q.tar.gz", "sha256": "{SUM}", "size": 10}}"#
                ),
                "not a web address",
            ),
            (
                format!(r#"{{"url": "q.tar.gz", "sha256": "{SUM}", "size": 10}}"#),
                "not a web address",
            ),
            (
                format!(r#"{{"url": "file:///etc/passwd", "sha256": "{SUM}", "size": 10}}"#),
                "not a web address",
            ),
        ] {
            let got = with(&entry).unwrap_err();
            assert!(got.contains(why), "{entry}: {got}");
        }
    }

    /// Versions compare as versions, not as text, and only a strictly newer one is an update.
    #[test]
    fn only_a_newer_version_is_an_update() {
        let v = |s: &str| Version::parse(s).unwrap();
        assert!(v("0.2.1") > v("0.2.0"));
        assert!(v("0.10.0") > v("0.9.9"), "not compared as text");
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(
            v("0.2.0") > v("0.2.0-rc.1"),
            "a release is newer than its candidates"
        );
        assert!(v("0.2.0-rc.2") > v("0.2.0-rc.1"));
        assert!(v("0.2.0") <= v("0.2.0"));
        assert!(v("0.1.9") <= v("0.2.0"));

        let state = |latest: &str| State {
            latest: Some(latest.into()),
            ..State::default()
        };
        let current = current_version();
        let newer = Version::new(current.major, current.minor, current.patch + 1);
        assert_eq!(state(&newer.to_string()).newer(), Some(newer));
        assert_eq!(state(&current.to_string()).newer(), None);
        assert_eq!(state("0.0.1").newer(), None);
        assert_eq!(state("not a version").newer(), None);
        assert_eq!(State::default().newer(), None);
    }

    #[test]
    fn the_install_method_follows_from_the_path() {
        let homebrew = |prefix: &str| Install::Homebrew {
            prefix: PathBuf::from(prefix),
        };
        for (path, want) in [
            (
                "/opt/homebrew/Cellar/quark/0.2.0/bin/quark",
                homebrew("/opt/homebrew"),
            ),
            (
                "/usr/local/Cellar/quark/0.2.0/bin/quark",
                homebrew("/usr/local"),
            ),
            (
                "/home/linuxbrew/.linuxbrew/Cellar/quark/0.2.0_1/bin/quark",
                homebrew("/home/linuxbrew/.linuxbrew"),
            ),
            // Another formula's Cellar directory is not this formula's installation.
            (
                "/opt/homebrew/Cellar/quarkus/3.0/bin/quark",
                Install::Standalone,
            ),
            ("/opt/homebrew/bin/quark", Install::Standalone),
            ("/usr/local/bin/quark", Install::Standalone),
            ("/home/ada/bin/quark", Install::Standalone),
            ("/home/ada/.local/bin/quark", Install::Standalone),
            (
                "/home/ada/src/quark/target/release/quark",
                Install::Source(Built::Tree),
            ),
            (
                "/home/ada/src/quark/target/debug/quark",
                Install::Source(Built::Tree),
            ),
            (
                "/home/ada/src/quark/target/x86_64-unknown-linux-musl/release/quark",
                Install::Source(Built::Tree),
            ),
            // The words alone are not a build directory.
            ("/srv/release/quark", Install::Standalone),
            ("/srv/target/quark", Install::Standalone),
        ] {
            assert_eq!(Install::detect(Path::new(path)), want, "{path}");
        }
    }

    #[test]
    fn a_build_from_source_is_known_by_what_cargo_leaves_beside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let touch = |rel: &str, body: &str| {
            let p = tmp.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
            p
        };

        // A target directory with a name of its own, as CARGO_TARGET_DIR makes them.
        let built = touch("builds/cli/debug/quark", "");
        assert_eq!(Install::detect(&built), Install::Standalone);
        touch("builds/cli/debug/.cargo-lock", "");
        assert_eq!(Install::detect(&built), Install::Source(Built::Tree));
        // A test executable, one directory further in.
        let test = touch("builds/cli/debug/deps/quark-0123abcd", "");
        assert_eq!(Install::detect(&test), Install::Source(Built::Tree));

        // cargo install: listed in cargo's record under its package.
        let installed = touch("cargo/bin/quark", "");
        assert_eq!(Install::detect(&installed), Install::Standalone);
        touch(
            "cargo/.crates.toml",
            "[v1]\n\"ripgrep 14.1.0 (registry+https://github.com/rust-lang/crates.io-index)\" = [\"rg\"]\n",
        );
        assert_eq!(
            Install::detect(&installed),
            Install::Standalone,
            "a release binary kept in cargo's directory is still a release binary"
        );
        touch(
            "cargo/.crates.toml",
            "[v1]\n\"quark-cli 0.2.0 (git+https://github.com/breezyindustries/quark#0123abcd)\" = [\"quark\"]\n",
        );
        assert_eq!(
            Install::detect(&installed),
            Install::Source(Built::Installed)
        );
    }

    fn running(install: Install, exe: &Path) -> Running {
        Running {
            exe: exe.to_path_buf(),
            install,
        }
    }

    #[cfg(unix)]
    #[test]
    fn automatic_updates_have_their_off_switches() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("quark");
        let standalone = running(Install::Standalone, &exe);
        let on = Settings { auto: true };
        let quiet = Switches::default();
        let reason = |s: Switches, settings: Settings, r: &Running| {
            let auto = Auto::decide(s, settings, r);
            assert_eq!(auto.enabled, auto.reason.is_none());
            auto.reason
        };

        if target().is_some() {
            assert_eq!(reason(quiet, on, &standalone), None);
        }
        assert_eq!(
            reason(
                Switches {
                    no_update: true,
                    ..quiet
                },
                on,
                &standalone
            )
            .as_deref(),
            Some("QUARK_NO_UPDATE is set")
        );
        assert_eq!(
            reason(Switches { ci: true, ..quiet }, on, &standalone).as_deref(),
            Some("CI is set")
        );
        assert_eq!(
            reason(quiet, Settings { auto: false }, &standalone).as_deref(),
            Some("turned off with quark update --auto off")
        );
        // A copy that cannot update itself does not try, whatever the setting.
        assert_eq!(
            reason(quiet, on, &running(Install::Source(Built::Tree), &exe)).as_deref(),
            Some("this copy was built from source")
        );
        assert_eq!(
            reason(quiet, on, &running(Install::Source(Built::Installed), &exe)).as_deref(),
            Some("this copy was installed with cargo install")
        );
        let nowhere = running(Install::Standalone, Path::new("/no/such/directory/quark"));
        if target().is_some() {
            assert_eq!(
                reason(quiet, on, &nowhere).as_deref(),
                Some("/no/such/directory cannot be written to by this user")
            );
        }

        // Homebrew: its own switch counts, and only for a copy Homebrew installed.
        let prefix = tmp.path().join("homebrew");
        let brewed = running(
            Install::Homebrew {
                prefix: prefix.clone(),
            },
            &prefix.join("Cellar/quark/0.2.0/bin/quark"),
        );
        assert!(
            reason(quiet, on, &brewed)
                .unwrap()
                .starts_with("Homebrew's brew is not at ")
        );
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::write(prefix.join("bin/brew"), "").unwrap();
        assert_eq!(reason(quiet, on, &brewed), None);
        let brew_off = Switches {
            brew_no_auto_update: true,
            ..quiet
        };
        assert_eq!(
            reason(brew_off, on, &brewed).as_deref(),
            Some("HOMEBREW_NO_AUTO_UPDATE is set")
        );
        if target().is_some() {
            assert_eq!(reason(brew_off, on, &standalone), None);
        }
    }

    #[test]
    fn a_check_is_due_once_a_day() {
        let now = Utc::now();
        let checked = |ago: chrono::Duration| State {
            checked_at: Some(now - ago),
            ..State::default()
        };
        assert!(State::default().due(now), "never checked");
        assert!(!checked(chrono::Duration::seconds(1)).due(now));
        assert!(!checked(chrono::Duration::hours(23)).due(now));
        assert!(!checked(chrono::Duration::minutes(24 * 60 - 1)).due(now));
        assert!(checked(chrono::Duration::hours(24)).due(now));
        assert!(checked(chrono::Duration::days(30)).due(now));
        assert!(
            checked(chrono::Duration::hours(-2)).due(now),
            "a check in the future is a clock that was wrong"
        );
    }

    #[test]
    fn the_record_and_the_setting_survive_a_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        assert_eq!(State::load(&dir), State::default());
        assert_eq!(Settings::load(&dir), Settings { auto: true });

        Settings { auto: false }.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), Settings { auto: false });
        std::fs::write(dir.join("settings.json"), "not json").unwrap();
        assert_eq!(Settings::load(&dir), Settings { auto: true });

        record(&dir, Some(&Version::new(9, 9, 9)), Outcome::Available, None);
        let state = State::load(&dir);
        assert_eq!(state.latest.as_deref(), Some("9.9.9"));
        assert_eq!(state.outcome, Some(Outcome::Available));
        // What a check found is not when the automatic check last ran: that one is still due.
        assert!(state.checked_at.is_none() && state.due(Utc::now()));
        // A failed check keeps the version the one before it saw.
        record(&dir, None, Outcome::Failed, Some("no network".into()));
        let state = State::load(&dir);
        assert_eq!(state.latest.as_deref(), Some("9.9.9"));
        assert_eq!(state.outcome, Some(Outcome::Failed));
        assert_eq!(state.detail.as_deref(), Some("no network"));
        let text = std::fs::read_to_string(dir.join("state.json")).unwrap();
        assert!(text.contains("\"outcome\": \"failed\""), "{text}");
        // And the time of the automatic check stays through whatever is written down after it.
        let at = Utc::now() - chrono::Duration::hours(3);
        let checked = State {
            checked_at: Some(at),
            ..State::load(&dir)
        };
        checked.save(&dir).unwrap();
        record(&dir, Some(&Version::new(9, 9, 9)), Outcome::Current, None);
        let state = State::load(&dir);
        assert_eq!(
            (state.checked_at, state.outcome),
            (Some(at), Some(Outcome::Current))
        );
        assert_eq!(state.detail, None);
    }

    #[test]
    fn one_lock_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        let first = Lock::take(&dir).expect("nothing holds it");
        assert!(Lock::take(&dir).is_none(), "held");
        assert!(Lock::adopt(&dir, "").is_none());
        assert!(Lock::adopt(&dir, "someone else's").is_none());

        // The check adopts the lock by its token and lets go when it is done.
        let adopted = Lock::adopt(&dir, &first.token).expect("the token is the lock's");
        adopted.release();
        assert!(!Lock::path(&dir).exists());
        let second = Lock::take(&dir).expect("free again");

        // A lock from a check that died is taken over, and the dead check's release, should it
        // come after all, leaves the new lock alone.
        let old = SystemTime::now() - LOCK_STALE_AFTER - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(Lock::path(&dir))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let third = Lock::take(&dir).expect("a stale lock is taken over");
        assert_ne!(second.token, third.token);
        second.release();
        assert!(Lock::path(&dir).exists(), "not the old holder's to remove");
        assert!(Lock::take(&dir).is_none());
        third.release();
        assert!(!Lock::path(&dir).exists());
    }

    #[test]
    fn two_unread_updates_are_one_notice() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        let v = |s: &str| Version::parse(s).unwrap();
        leave_notice(&dir, &v("0.2.0"), &v("0.2.1"));
        leave_notice(&dir, &v("0.2.1"), &v("0.2.2"));
        assert_eq!(
            read_json::<Notice>(&dir.join("notice.json")),
            Some(Notice {
                from: "0.2.0".into(),
                to: "0.2.2".into()
            })
        );
    }

    #[test]
    fn every_system_with_a_release_has_a_target() {
        let systems = [
            ("macos", "aarch64"),
            ("macos", "x86_64"),
            ("linux", "aarch64"),
            ("linux", "x86_64"),
        ];
        let mut targets: Vec<_> = systems
            .iter()
            .map(|(os, arch)| target_of(os, arch).unwrap())
            .collect();
        targets.sort();
        let mut released = TARGETS.to_vec();
        released.sort();
        assert_eq!(targets, released);
        for (os, arch) in [
            ("windows", "x86_64"),
            ("freebsd", "x86_64"),
            ("linux", "riscv64"),
        ] {
            assert_eq!(target_of(os, arch), None, "{os}/{arch}");
        }
    }

    /// The real feed is read over HTTPS, and what it names is fetched over HTTPS or not at all.
    /// Refused before anything is asked for: no request leaves this test.
    #[test]
    fn a_feed_read_over_https_cannot_send_the_download_elsewhere() {
        let asset = Asset {
            url: "http://example.com/quark-9.9.9.tar.gz".into(),
            sha256: SUM.into(),
            size: 4096,
        };
        let e = download(&asset, "https://example.com/latest.json").unwrap_err();
        assert_eq!(e.code, "update_refused");
        assert_eq!(e.exit, quark_model::exit::FAILED);
        assert_eq!(
            e.message,
            "The update feed points at http://example.com/quark-9.9.9.tar.gz, which is not an HTTPS address."
        );
    }

    #[test]
    fn the_formula_is_named_in_full() {
        assert_eq!(formula(), "breezyindustries/quark/quark");
        assert_eq!(
            FEED,
            "https://github.com/breezyindustries/quark/releases/latest/download/latest.json"
        );
    }

    #[test]
    fn a_homebrew_copy_is_named_after_the_tap_it_came_from() {
        let tmp = tempfile::tempdir().unwrap();
        let keg = tmp.path().join("opt").join(FORMULA);
        std::fs::create_dir_all(&keg).unwrap();
        assert_eq!(installed_formula(tmp.path()), formula(), "no receipt");
        for (receipt, want) in [
            (r#"{"source": {"tap": "ada/quark"}}"#, "ada/quark/quark"),
            (r#"{"source": {"tap": "ada/tools"}}"#, "ada/tools/quark"),
            // A receipt that names no tap, or something that is not one.
            (r#"{"source": {"tap": null}}"#, &formula()),
            (r#"{"source": {"tap": "quark"}}"#, &formula()),
            (r#"{"source": {"tap": "--force/quark"}}"#, &formula()),
            (r#"{"source": {"tap": "../quark"}}"#, &formula()),
            (r#"{"source": {"tap": "ada/quark/more"}}"#, &formula()),
            ("{}", &formula()),
            ("not JSON", &formula()),
        ] {
            std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
            assert_eq!(installed_formula(tmp.path()), want, "{receipt}");
        }
    }
}
