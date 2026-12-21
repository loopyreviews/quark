//! What a release publishes is what the command reads.
//!
//! The release workflow builds a tarball for each target, `deploy/release/assemble.sh` writes
//! the checksums and the feed that name them, and `deploy/homebrew/formula.sh` writes the
//! formula, which the Homebrew tap fetches from the release. `quark update` on someone's machine
//! then asks that feed for the tarball of its own target, or asks Homebrew for that formula.
//! These tests run the release's own scripts on stand-in tarballs and read the result with the
//! command's own code, so the two cannot drift apart without a test saying so.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

use quark_cli::update::{self, Feed, REPOSITORY, TARGETS};
use sha2::{Digest, Sha256};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn tarball(target: &str) -> String {
    format!("quark-{VERSION}-{target}.tar.gz")
}

/// Runs one of the release's scripts and returns what it printed.
fn script(rel: &str, args: &[&Path]) -> String {
    let out = Command::new("bash")
        .arg(root().join(rel))
        .args(args)
        .output()
        .expect("bash runs the release's scripts");
    assert!(
        out.status.success(),
        "{rel} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A release's directory, with a stand-in for each tarball and what `assemble.sh` adds.
fn assembled() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for target in TARGETS {
        std::fs::write(
            dir.path().join(tarball(target)),
            format!("A stand-in for the {target} build.\n"),
        )
        .unwrap();
    }
    script("deploy/release/assemble.sh", &[dir.path()]);
    dir
}

fn sha256(path: &Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
}

fn sorted<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut names: Vec<&str> = names.into_iter().collect();
    names.sort_unstable();
    names
}

#[test]
fn the_version_of_a_release_is_this_commands() {
    assert_eq!(script("deploy/release/version.sh", &[]).trim(), VERSION);
    assert_eq!(
        script(
            "deploy/release/version.sh",
            &[Path::new(&format!("v{VERSION}"))]
        )
        .trim(),
        VERSION
    );
}

#[test]
fn the_feed_a_release_publishes_is_one_the_command_reads() {
    let dir = assembled();
    let feed = Feed::parse(&std::fs::read(dir.path().join("latest.json")).unwrap())
        .expect("the release's feed is a feed");
    assert_eq!(feed.version.to_string(), VERSION);
    assert_eq!(sorted(feed.targets()), sorted(TARGETS));

    let mut sums = Vec::new();
    for target in TARGETS {
        let file = tarball(target);
        let path = dir.path().join(&file);
        let asset = feed.asset(target).expect("an asset the command accepts");
        // The address GitHub serves a release's file at, which is where the workflow puts it.
        assert_eq!(
            asset.url,
            format!("{REPOSITORY}/releases/download/v{VERSION}/{file}")
        );
        assert_eq!(asset.sha256, sha256(&path));
        assert_eq!(asset.size, std::fs::metadata(&path).unwrap().len());
        sums.push(format!("{}  {file}", sha256(&path)));
    }
    // The checksums people check by hand say the same as the feed.
    let published = std::fs::read_to_string(dir.path().join("SHA256SUMS")).unwrap();
    assert_eq!(
        sorted(published.lines()),
        sorted(sums.iter().map(String::as_str))
    );
}

#[test]
fn the_release_workflow_builds_the_targets_the_command_asks_for() {
    let text = std::fs::read_to_string(root().join(".github/workflows/release.yml")).unwrap();
    let workflow: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
    let legs = workflow["jobs"]["build"]["strategy"]["matrix"]["include"]
        .as_sequence()
        .expect("the build job has a matrix");
    let built: Vec<&str> = legs
        .iter()
        .map(|leg| leg["target"].as_str().expect("each leg names its target"))
        .collect();
    assert_eq!(sorted(built), sorted(TARGETS));
}

/// A release publishes its formula as `quark.rb`, and the tap's own workflow fetches that file
/// from the newest release of this repository. The tap is the one `quark update` upgrades from:
/// Homebrew reads the tap OWNER/NAME from the repository OWNER/homebrew-NAME.
#[test]
fn the_tap_fetches_the_formula_a_release_publishes() {
    let release = std::fs::read_to_string(root().join(".github/workflows/release.yml")).unwrap();
    assert!(
        release.contains("deploy/homebrew/formula.sh \"$VERSION\" dist/SHA256SUMS > dist/quark.rb"),
        "the release workflow writes the formula beside the release's other files"
    );
    assert!(
        release.contains("gh release create \"$tag\" dist/*"),
        "the release workflow publishes every file it assembled"
    );

    let text = std::fs::read_to_string(root().join("deploy/homebrew/tap/update.yml")).unwrap();
    let tap: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
    assert_eq!(tap["env"]["SOURCE"].as_str(), Some(REPOSITORY));
    assert!(
        text.contains("address=\"$SOURCE/releases/latest/download/quark.rb\""),
        "the tap fetches quark.rb from the newest release"
    );

    let formula = update::formula();
    let mut parts = formula.split('/');
    let (owner, name, formula_name) = (
        parts.next().unwrap(),
        parts.next().unwrap(),
        parts.next().unwrap(),
    );
    assert_eq!(parts.next(), None, "{formula}");
    assert_eq!(formula_name, "quark");
    assert!(
        text.contains(&format!("--repo {owner}/homebrew-{name}\n")),
        "the tap's workflow names the repository Homebrew reads {owner}/{name} from"
    );
    let readme = std::fs::read_to_string(root().join("deploy/homebrew/tap/README.md")).unwrap();
    assert!(
        readme.contains(&format!("\nbrew install {formula}\n")),
        "the tap's README installs the formula quark update upgrades"
    );
}

#[test]
fn the_formula_installs_the_tarball_of_each_system() {
    let dir = assembled();
    let formula = script(
        "deploy/homebrew/formula.sh",
        &[Path::new(VERSION), &dir.path().join("SHA256SUMS")],
    );
    // The class is the formula's name, which is the last part of what `quark update` upgrades.
    assert!(formula.contains("\nclass Quark < Formula\n"), "{formula}");
    assert!(
        formula.contains(&format!("\n  version \"{VERSION}\"\n")),
        "{formula}"
    );
    for (system, target) in [
        ("on_macos do\n    on_arm do", "aarch64-apple-darwin"),
        ("    on_intel do", "x86_64-apple-darwin"),
        ("on_linux do\n    on_arm do", "aarch64-unknown-linux-musl"),
        ("    on_intel do", "x86_64-unknown-linux-musl"),
    ] {
        let file = tarball(target);
        let block = format!(
            "{system}\n      url \"{REPOSITORY}/releases/download/v{VERSION}/{file}\"\n      sha256 \"{}\"\n    end\n",
            sha256(&dir.path().join(&file))
        );
        assert!(formula.contains(&block), "{target}:\n{formula}");
    }
    assert_eq!(sorted(TARGETS).len(), formula.matches("sha256 \"").count());
    // Completions come from the command itself, and the test asks it for its version: both
    // are commands that never start a check for a newer release.
    assert!(
        formula.contains("generate_completions_from_executable(bin/\"quark\", \"completion\")")
    );
    assert!(formula.contains("shell_output(\"#{bin}/quark --version\")"));
    assert!(!formula.contains('@'), "a placeholder was left:\n{formula}");
}

/// The quickstart's "From a release" tab downloads a tarball by version and target. It names
/// this version, so the docs a server serves install the command of that server, and a version
/// bump that forgets the tab fails here.
#[test]
fn the_quickstart_downloads_a_tarball_the_release_has() {
    let text = std::fs::read_to_string(root().join("docs/guide/getting-started.md")).unwrap();
    let tab = text
        .split("```sh title=\"From a release\"\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("the quickstart has a tab for installing from a release");
    let set = |name: &str| {
        tab.lines()
            .find_map(|line| line.trim().strip_prefix(&format!("{name}=")))
            .unwrap_or_else(|| panic!("the tab sets {name}:\n{tab}"))
    };
    assert_eq!(
        set("version"),
        VERSION,
        "docs/guide/getting-started.md names another version than Cargo.toml"
    );
    // The target it starts from is one a release is built for, and it lists the others.
    let target = set("target");
    assert!(TARGETS.contains(&target), "{target}");
    for other in TARGETS {
        assert!(
            tab.contains(other),
            "the tab does not mention {other}:\n{tab}"
        );
    }
    // The address it downloads is where the release puts that tarball.
    let address = tab
        .split('"')
        .find(|part| part.starts_with("https://") && part.contains("$version"))
        .expect("the tab downloads from an address built from the version");
    assert_eq!(
        address
            .replace("$version", VERSION)
            .replace("$target", target),
        format!(
            "{REPOSITORY}/releases/download/v{VERSION}/{}",
            tarball(target)
        )
    );
}
