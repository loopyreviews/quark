//! `quark update`, and the check for a newer release that ordinary commands start.
//!
//! Everything here is local. The release feed and its tarballs are served by the fake, and the
//! command under test is a copy of the built one, installed in a temporary directory the way a
//! release binary, a Homebrew keg or a build from source would be. That copy is what gets
//! replaced: no test asks the executable cargo built to update itself.

#![cfg(unix)]

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{Fake, Quark, Reply, info, me, write};

/// The version of the command under test.
const THIS: &str = env!("CARGO_PKG_VERSION");
/// A release newer than any real one.
const NEW: &str = "9.9.9";
/// Where the fake serves the feed.
const FEED: &str = "/api/updates/latest.json";
/// A command like any other: it needs no server and prints the same text every time.
const ORDINARY: &[&str] = &["explain", "exit-codes"];

// ---------------------------------------------------------------------------------------------
// Releases on the fake
// ---------------------------------------------------------------------------------------------

/// The target the release for this machine is built for.
fn target() -> &'static str {
    quark_cli::update::target().expect("the tests run on a system quark is released for")
}

/// What a release's `quark` is here: a script that answers `--version` as that version would.
fn program(version: &str) -> String {
    format!("#!/bin/sh\necho \"quark {version}\"\n")
}

/// A release tarball with one file in it.
fn tarball_of(name: &str, body: &[u8]) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut archive = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.set_size(body.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    archive.append_data(&mut header, name, body).unwrap();
    archive.into_inner().unwrap().finish().unwrap()
}

/// The tarball of a release: `quark`, and nothing else.
fn tarball(version: &str) -> Vec<u8> {
    tarball_of("quark", program(version).as_bytes())
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn asset_path(version: &str) -> String {
    format!("/api/updates/quark-{version}-{}.tar.gz", target())
}

/// The feed of a release whose tarball for this machine is `tarball`.
fn feed(fake: &Fake, version: &str, tarball: &[u8]) -> Value {
    let mut assets = serde_json::Map::new();
    assets.insert(
        target().to_string(),
        json!({
            "url": format!("{}{}", fake.url(), asset_path(version)),
            "sha256": sha256(tarball),
            "size": tarball.len(),
        }),
    );
    // Another platform's entry, in a shape of its own: none of this machine's business.
    assets.insert("wasm32-wasip2".to_string(), json!(["not", "for", "here"]));
    json!({"version": version, "assets": assets})
}

/// Publishes a release on the fake: its feed, and the tarball the feed names.
fn publish(fake: &Fake, version: &str, tarball: &[u8]) {
    fake.ok("GET", FEED, feed(fake, version, tarball));
    fake.on(
        "GET",
        &asset_path(version),
        vec![Reply::bytes(200, tarball.to_vec())],
    );
}

/// The same bytes without a Content-Length, as a proxy that re-encodes would send them.
fn chunked(body: Vec<u8>) -> Reply {
    Reply {
        chunks: Some(vec![(Duration::ZERO, body)]),
        ..Reply::bytes(200, Vec::new())
    }
}

// ---------------------------------------------------------------------------------------------
// Installed copies of the command
// ---------------------------------------------------------------------------------------------

/// Puts the built command at `to`: a hard link where the file system allows it, else a copy
/// made by `cp`. Either way this process never has the file open for writing; a test running
/// beside this one could otherwise inherit that, and the copy could not be executed.
fn put_command(to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    let built = env!("CARGO_BIN_EXE_quark");
    if std::fs::hard_link(built, to).is_ok() {
        return;
    }
    let status = Command::new("cp").arg(built).arg(to).status().unwrap();
    assert!(status.success(), "cp {built} {} failed", to.display());
}

/// A copy of the command installed at `rel` under a home of its own, looking for releases on
/// the fake and nowhere else, with nothing turning automatic updates off.
fn install_at(fake: &Fake, rel: &str) -> Quark {
    let mut q = Quark::bare();
    let exe = q.path(rel);
    put_command(&exe);
    q.exe = exe;
    q.unset("QUARK_NO_UPDATE");
    q.set("QUARK_UPDATE_FEED", &format!("{}{FEED}", fake.url()));
    q
}

/// A release binary someone unpacked into a directory of theirs.
fn standalone(fake: &Fake) -> Quark {
    install_at(fake, "opt/bin/quark")
}

/// True while the installed copy is still the command that was installed.
fn unchanged(q: &Quark) -> bool {
    std::fs::read(&q.exe).unwrap() == std::fs::read(env!("CARGO_BIN_EXE_quark")).unwrap()
}

/// What an executable answers to `--version`.
fn says(exe: &Path) -> String {
    let out = Command::new(exe)
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("QUARK_NO_UPDATE", "1")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The names in a directory, sorted.
fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// A script a test stands in for a program with.
fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Text with every run of blanks made one, to compare aligned rows.
fn squeezed(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// What the command keeps on disk
// ---------------------------------------------------------------------------------------------

fn update_dir(q: &Quark) -> PathBuf {
    q.config_dir().join("update")
}

fn lock(q: &Quark) -> PathBuf {
    update_dir(q).join("lock")
}

/// A JSON file's value; null when there is none.
fn read(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

fn state(q: &Quark) -> Value {
    read(&update_dir(q).join("state.json"))
}

fn notice(q: &Quark) -> Value {
    read(&update_dir(q).join("notice.json"))
}

/// Writes the record of a check that found nothing newer, this many hours ago.
fn checked_hours_ago(q: &Quark, hours: i64) {
    let at = chrono::Utc::now() - chrono::Duration::hours(hours);
    write(
        &q.config_dir(),
        "update/state.json",
        &json!({"checked_at": at, "latest": THIS, "outcome": "current"}).to_string(),
    );
}

/// Waits for the background check a command started to end, and returns what it wrote down.
/// The command took the lock before it started the check, and the check gives it back last.
fn settle(q: &Quark) -> Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    while lock(q).exists() {
        assert!(
            Instant::now() < deadline,
            "the background check did not end; its record: {}",
            state(q)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    state(q)
}

// ---------------------------------------------------------------------------------------------
// quark update --check, --auto
// ---------------------------------------------------------------------------------------------

#[test]
fn check_reports_and_changes_nothing() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let mut q = standalone(&fake);
    // Signed in somewhere: none of that is the feed's business.
    q.set("QUARK_SERVER", "https://quark.example.com");
    q.set("QUARK_TOKEN", "qk_not_for_the_feed");
    let path = q.exe.canonicalize().unwrap();

    let r = q.run(&["update", "--check"]);
    assert_eq!((r.code, r.stderr.as_str()), (0, ""), "{}", r.stdout);
    assert_eq!(
        r.json(),
        json!({
            "current": THIS,
            "latest": NEW,
            "available": true,
            "install": {"method": "standalone", "path": path, "updates_itself": true, "reason": null},
            "auto": {"enabled": true, "setting": true, "reason": null},
        })
    );
    // Only the feed was asked for, as quark and without the token of any server.
    let seen = fake.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(
        (seen[0].method.as_str(), seen[0].path.as_str()),
        ("GET", FEED)
    );
    assert_eq!(seen[0].header("authorization"), None);
    assert!(
        seen[0]
            .header("user-agent")
            .is_some_and(|ua| ua.starts_with(&format!("quark/{THIS} "))),
        "{:?}",
        seen[0].headers
    );
    assert!(unchanged(&q), "--check installs nothing");
    // What it learned is written down, for quark version and quark doctor. Looking by hand is
    // not the automatic check, which keeps its own time.
    let s = state(&q);
    assert_eq!(
        (&s["latest"], &s["outcome"]),
        (&json!(NEW), &json!("available"))
    );
    assert!(s["checked_at"].is_null(), "{s}");
    assert!(!lock(&q).exists() && notice(&q).is_null());

    let r = q.run(&["update", "--check", "-o", "table"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        squeezed(&r.stdout),
        [
            format!("current: {THIS}"),
            format!("latest: {NEW}"),
            "status: an update is available: run quark update".to_string(),
            format!("installed: as a release binary, at {}", path.display()),
            "automatic: on".to_string(),
        ]
    );

    // The switches for automatic updates, each with its reason.
    let auto = |q: &Quark| q.run(&["update", "--check"]).json()["auto"].clone();
    q.set("QUARK_NO_UPDATE", "1");
    assert_eq!(
        auto(&q),
        json!({"enabled": false, "setting": true, "reason": "QUARK_NO_UPDATE is set"})
    );
    q.unset("QUARK_NO_UPDATE").set("CI", "true");
    assert_eq!(
        auto(&q),
        json!({"enabled": false, "setting": true, "reason": "CI is set"})
    );
    let r = q.run(&["update", "--check", "-o", "table"]);
    assert!(
        squeezed(&r.stdout).contains(&"automatic: off (CI is set)".to_string()),
        "{}",
        r.stdout
    );
    // Said no: the same as not said.
    q.set("CI", "").set("QUARK_NO_UPDATE", "0");
    assert_eq!(auto(&q)["enabled"], true);
}

#[test]
fn automatic_updates_are_a_setting_that_is_kept() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let q = standalone(&fake);
    let settings = update_dir(&q).join("settings.json");
    assert!(!settings.exists(), "nothing is saved until someone says");

    let r = q.run(&["update", "--auto", "off"]);
    assert_eq!((r.code, r.stderr.as_str()), (0, ""));
    assert_eq!(
        r.json(),
        json!({"auto": {"enabled": false, "setting": false, "reason": "turned off with quark update --auto off"}})
    );
    assert_eq!(read(&settings), json!({"auto": false}));
    assert_eq!(
        q.run(&["update", "--check"]).json()["auto"]["enabled"],
        false
    );
    assert_eq!(
        q.run(&["update", "--auto", "off", "-o", "table"]).stdout,
        "Automatic updates are off. quark update still updates when you ask.\n"
    );

    let r = q.run(&["update", "--auto", "on"]);
    assert_eq!(
        r.json(),
        json!({"auto": {"enabled": true, "setting": true, "reason": null}})
    );
    assert_eq!(read(&settings), json!({"auto": true}));
    assert_eq!(
        q.run(&["update", "--auto", "on", "-o", "table"]).stdout,
        "Automatic updates are on: quark checks once a day and updates itself.\n"
    );
    // The setting is kept beside the profiles, not in them.
    assert!(!q.config_dir().join("config.json").exists());
    // Setting it asks no one and installs nothing.
    assert!(fake.requests("GET", &asset_path(NEW)).is_empty());
    assert!(unchanged(&q));

    // On, where something else still turns them off: the command says so.
    let mut ci = standalone(&fake);
    ci.set("CI", "1");
    assert_eq!(
        ci.run(&["update", "--auto", "on", "-o", "table"]).stdout,
        "Automatic updates are on, but will not happen here: CI is set.\n"
    );

    // One thing at a time.
    for args in [
        &["update", "--check", "--auto", "on"][..],
        &["update", "--auto", "sometimes"],
        &["update", "--auto"],
    ] {
        let r = q.run(args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
    }
}

// ---------------------------------------------------------------------------------------------
// quark update: a release binary
// ---------------------------------------------------------------------------------------------

#[test]
fn a_release_binary_is_replaced_by_the_newer_release() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let mut q = standalone(&fake);
    // By hand it works, whatever turns the automatic kind off.
    q.set("QUARK_NO_UPDATE", "1").set("CI", "true");
    assert_eq!(q.run(&["update", "--auto", "off"]).code, 0);

    let r = q.run(&["update"]);
    assert_eq!((r.code, r.stderr.as_str()), (0, ""), "{}", r.stdout);
    assert_eq!(
        r.json(),
        json!({"updated": true, "previous": THIS, "current": NEW, "latest": NEW})
    );
    // The new executable is in place of the old one, as executable as it was, alone.
    assert_eq!(std::fs::read_to_string(&q.exe).unwrap(), program(NEW));
    assert_eq!(says(&q.exe), format!("quark {NEW}\n"));
    let mode = std::fs::metadata(&q.exe).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "{mode:o}");
    assert_eq!(files_in(q.exe.parent().unwrap()), ["quark"]);
    assert_eq!(fake.requests("GET", &asset_path(NEW)).len(), 1);
    let download = &fake.requests("GET", &asset_path(NEW))[0];
    assert_eq!(download.header("authorization"), None);
    assert_eq!(state(&q)["outcome"], "updated");
    // An update a person made needs no notice afterwards.
    assert!(notice(&q).is_null());

    // For a person, one sentence.
    let q = standalone(&fake);
    let r = q.run(&["update", "-o", "table"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, format!("Updated quark {THIS} -> {NEW}.\n"));
    assert_eq!(says(&q.exe), format!("quark {NEW}\n"));

    // A tarball that keeps quark in a directory of its own is as good.
    let fake = Fake::start();
    let nested = tarball_of(
        &format!("quark-{NEW}-{}/quark", target()),
        program(NEW).as_bytes(),
    );
    publish(&fake, NEW, &nested);
    let q = standalone(&fake);
    assert_eq!(q.run(&["update"]).json()["updated"], true);
    assert_eq!(says(&q.exe), format!("quark {NEW}\n"));
}

#[test]
fn a_download_that_is_not_what_the_release_names_is_refused() {
    let fake = Fake::start();
    let q = standalone(&fake);
    let good = tarball(NEW);
    let with = |key: &str, value: Value| {
        let mut f = feed(&fake, NEW, &good);
        f["assets"][target()][key] = value;
        f
    };
    let mut tampered = good.clone();
    let middle = tampered.len() / 2;
    tampered[middle] ^= 0x01;
    let other_version = tarball("9.9.8");
    let no_quark = tarball_of("README.md", b"Nothing to run here.\n");
    let not_a_program = tarball_of("quark", b"This is not a program.\n");
    let not_an_archive = b"This is not an archive at all.".to_vec();
    let length = good.len();

    // (what is wrong, the feed, what the download answers, what the refusal says)
    let cases: Vec<(&str, Value, Reply, String)> = vec![
        (
            "another SHA-256 than the release names",
            with("sha256", json!(sha256(b"something else"))),
            Reply::bytes(200, good.clone()),
            format!(
                "has SHA-256 {}, and the release says {}",
                sha256(&good),
                sha256(b"something else")
            ),
        ),
        (
            "bytes changed on the way",
            feed(&fake, NEW, &good),
            Reply::bytes(200, tampered.clone()),
            format!(
                "has SHA-256 {}, and the release says {}",
                sha256(&tampered),
                sha256(&good)
            ),
        ),
        (
            "longer than the release names",
            with("size", json!(length - 1)),
            Reply::bytes(200, good.clone()),
            format!(
                "is {length} bytes, and the release says {} bytes",
                length - 1
            ),
        ),
        (
            "shorter than the release names",
            with("size", json!(length + 1)),
            Reply::bytes(200, good.clone()),
            format!(
                "is {length} bytes, and the release says {} bytes",
                length + 1
            ),
        ),
        (
            "longer than the release names, with no length announced",
            with("size", json!(length - 1)),
            chunked(good.clone()),
            format!(
                "is more than {} bytes, and the release says {} bytes",
                length - 1,
                length - 1
            ),
        ),
        (
            "shorter than the release names, with no length announced",
            with("size", json!(length + 1)),
            chunked(good.clone()),
            format!(
                "is {length} bytes, and the release says {} bytes",
                length + 1
            ),
        ),
        (
            "an archive without quark",
            feed(&fake, NEW, &no_quark),
            Reply::bytes(200, no_quark.clone()),
            "The release's archive cannot be used: there is no quark in it".to_string(),
        ),
        (
            "not an archive",
            feed(&fake, NEW, &not_an_archive),
            Reply::bytes(200, not_an_archive.clone()),
            "The release's archive cannot be used".to_string(),
        ),
        (
            "another version than the feed names",
            feed(&fake, NEW, &other_version),
            Reply::bytes(200, other_version.clone()),
            format!("says it is quark 9.9.8, not {NEW}"),
        ),
        (
            "a quark that does not run here",
            feed(&fake, NEW, &not_a_program),
            Reply::bytes(200, not_a_program.clone()),
            "does not run on this machine".to_string(),
        ),
    ];
    for (what, feed, download, says) in cases {
        fake.ok("GET", FEED, feed);
        fake.on("GET", &asset_path(NEW), vec![download]);
        let r = q.run(&["update"]);
        assert_eq!((r.code, r.stdout.as_str()), (1, ""), "{what}: {}", r.stderr);
        let e = r.error();
        assert_eq!(e["code"], "update_refused", "{what}: {e}");
        assert!(
            e["message"].as_str().unwrap().contains(&says),
            "{what}: {e}"
        );
        assert!(
            e["hint"]
                .as_str()
                .unwrap()
                .starts_with("Nothing was changed."),
            "{what}: {e}"
        );
        assert!(unchanged(&q), "{what}: the old copy is still in place");
        assert_eq!(
            files_in(q.exe.parent().unwrap()),
            ["quark"],
            "{what}: nothing is left beside it"
        );
        let s = state(&q);
        assert_eq!(
            (&s["outcome"], &s["latest"]),
            (&json!("failed"), &json!(NEW)),
            "{what}"
        );
    }
    // And it still is the command it was.
    assert_eq!(says(&q.exe), format!("quark {THIS}\n"));
}

#[test]
fn an_older_or_equal_release_is_never_installed() {
    for (version, sentence) in [
        (
            THIS,
            format!("quark {THIS} is the newest release. Nothing to update.\n"),
        ),
        (
            "0.0.1",
            format!(
                "This is quark {THIS}, which is newer than the newest release (0.0.1). Nothing to update.\n"
            ),
        ),
    ] {
        let fake = Fake::start();
        // A tarball that would install if it were asked for.
        publish(&fake, version, &tarball(version));
        let q = standalone(&fake);

        let r = q.run(&["update"]);
        assert_eq!((r.code, r.stderr.as_str()), (0, ""), "{version}");
        assert_eq!(
            r.json(),
            json!({"updated": false, "current": THIS, "previous": null, "latest": version})
        );
        assert_eq!(q.run(&["update", "-o", "table"]).stdout, sentence);
        let v = q.run(&["update", "--check"]).json();
        assert_eq!(
            (&v["available"], &v["latest"]),
            (&json!(false), &json!(version))
        );
        assert!(
            squeezed(&q.run(&["update", "--check", "-o", "table"]).stdout)
                .contains(&"status: up to date".to_string())
        );

        assert!(fake.requests("GET", &asset_path(version)).is_empty());
        assert!(unchanged(&q), "{version}");
        assert_eq!(state(&q)["outcome"], "current");
        // Nor by itself.
        assert_eq!(q.run(ORDINARY).code, 0);
        checked_hours_ago(&q, 48);
        assert_eq!(q.run(ORDINARY).code, 0);
        assert_eq!(settle(&q)["outcome"], "current");
        assert!(fake.requests("GET", &asset_path(version)).is_empty());
        assert!(unchanged(&q) && notice(&q).is_null(), "{version}");
    }
}

#[test]
fn a_feed_that_cannot_be_used_changes_nothing() {
    let fake = Fake::start();
    let mut q = standalone(&fake);
    let cases = [
        (
            Reply::error(404, "not_found", "No such release."),
            "it answered 404 Not Found",
        ),
        (
            Reply::text(200, "<!DOCTYPE html><html>Sign in to this network</html>"),
            "it is not JSON",
        ),
        (
            Reply::ok(json!({"version": "latest"})),
            "\"latest\" is not a version",
        ),
        (Reply::ok(json!({"assets": {}})), "it is not a release feed"),
        (
            Reply::text(200, &" ".repeat(300 * 1024)),
            "it is longer than 262144 bytes",
        ),
    ];
    for (reply, why) in cases {
        fake.on("GET", FEED, vec![reply]);
        for args in [&["update"][..], &["update", "--check"]] {
            let r = q.run(args);
            assert_eq!((r.code, r.stdout.as_str()), (4, ""), "{why}: {}", r.stderr);
            let e = r.error();
            assert_eq!(e["code"], "unavailable", "{why}");
            let message = e["message"].as_str().unwrap();
            assert!(
                message.starts_with("Could not read the update feed at http://127.0.0.1:")
                    && message.contains(why),
                "{why}: {message}"
            );
        }
        assert_eq!(state(&q)["outcome"], "failed", "{why}");
        assert!(unchanged(&q), "{why}");
    }

    // A feed with nothing for this machine: there is a newer release, but not one to install.
    let mut elsewhere = feed(&fake, NEW, &tarball(NEW));
    elsewhere["assets"]
        .as_object_mut()
        .unwrap()
        .remove(target());
    fake.ok("GET", FEED, elsewhere);
    assert_eq!(q.run(&["update", "--check"]).json()["available"], true);
    let r = q.run(&["update"]);
    assert_eq!(r.code, 4, "{}", r.stderr);
    assert!(
        r.error()["message"].as_str().unwrap().ends_with(&format!(
            "cannot be used: it has no download for {}.",
            target()
        )),
        "{}",
        r.stderr
    );

    // A feed that is fine and a download that is gone.
    fake.ok("GET", FEED, feed(&fake, NEW, &tarball(NEW)));
    fake.on(
        "GET",
        &asset_path(NEW),
        vec![Reply::error(404, "not_found", "Gone.")],
    );
    let r = q.run(&["update"]);
    assert_eq!(r.code, 4, "{}", r.stderr);
    let message = r.error()["message"].as_str().unwrap().to_string();
    assert!(
        message.starts_with("Could not download http://127.0.0.1:")
            && message.ends_with("it answered 404 Not Found."),
        "{message}"
    );
    assert_eq!(state(&q)["outcome"], "available");

    // A feed that points away from the web.
    let mut elsewhere = feed(&fake, NEW, &tarball(NEW));
    elsewhere["assets"][target()]["url"] = json!("file:///etc/hosts");
    fake.ok("GET", FEED, elsewhere);
    let r = q.run(&["update"]);
    assert_eq!(r.code, 4, "{}", r.stderr);
    assert!(
        r.error()["message"]
            .as_str()
            .unwrap()
            .contains("is not a web address"),
        "{}",
        r.stderr
    );

    // No server at all, which is how it looks without a network.
    q.set("QUARK_UPDATE_FEED", "http://127.0.0.1:1/latest.json");
    let r = q.run(&["update"]);
    assert_eq!(r.code, 4, "{}", r.stderr);
    assert_eq!(r.error()["code"], "unavailable");
    // The automatic check meets the same, says nothing, and waits for tomorrow.
    assert!(std::fs::remove_file(update_dir(&q).join("state.json")).is_ok());
    let r = q.run(ORDINARY);
    assert_eq!((r.code, r.stderr.as_str()), (0, ""));
    let s = settle(&q);
    assert_eq!(s["outcome"], "failed", "{s}");
    assert!(s["checked_at"].is_string());

    assert!(unchanged(&q));
    assert_eq!(files_in(q.exe.parent().unwrap()), ["quark"]);
}

// ---------------------------------------------------------------------------------------------
// quark update: copies that are not replaced
// ---------------------------------------------------------------------------------------------

#[test]
fn a_copy_built_from_source_is_left_alone() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));

    // In a build directory, in one under a name of its own, and installed by cargo install.
    let in_tree = install_at(&fake, "src/quark/target/release/quark");
    let named = install_at(&fake, "builds/cli/debug/quark");
    write(named.home.path(), "builds/cli/debug/.cargo-lock", "");
    let installed = install_at(&fake, "cargo/bin/quark");
    write(
        installed.home.path(),
        "cargo/.crates.toml",
        "[v1]\n\"quark-cli 0.2.0 (git+https://github.com/breezyindustries/quark#0123abcd)\" = [\"quark\"]\n",
    );

    let cases = [
        (
            &in_tree,
            "this copy was built from source",
            "is a build from source, which quark does not replace.",
            "Build the new version where this one was built: git pull, then cargo build --release -p quark-cli.",
        ),
        (
            &named,
            "this copy was built from source",
            "is a build from source, which quark does not replace.",
            "Build the new version where this one was built: git pull, then cargo build --release -p quark-cli.",
        ),
        (
            &installed,
            "this copy was installed with cargo install",
            "was installed with cargo install, which quark does not replace.",
            "Run: cargo install --locked --git https://github.com/breezyindustries/quark quark-cli",
        ),
    ];
    for (q, reason, message, hint) in cases {
        let v = q.run(&["update", "--check"]).json();
        assert_eq!(
            v["install"],
            json!({
                "method": "source",
                "path": q.exe.canonicalize().unwrap(),
                "updates_itself": false,
                "reason": reason,
            })
        );
        assert_eq!(
            v["auto"],
            json!({"enabled": false, "setting": true, "reason": reason})
        );
        assert_eq!(v["available"], true);

        let r = q.run(&["update"]);
        assert_eq!((r.code, r.stdout.as_str()), (1, ""), "{}", r.stderr);
        let e = r.error();
        assert_eq!(e["code"], "not_updated");
        let said = e["message"].as_str().unwrap();
        assert!(
            said.starts_with(&format!("quark {NEW} is out, but this copy ("))
                && said.ends_with(message),
            "{said}"
        );
        assert_eq!(e["hint"], hint);
        // The newer release is known from now on, and that is all.
        let s = state(q);
        assert_eq!(
            (&s["outcome"], &s["latest"]),
            (&json!("available"), &json!(NEW))
        );

        // No command starts a check for a copy that could not act on it.
        std::fs::remove_file(update_dir(q).join("state.json")).unwrap();
        let feeds = fake.requests("GET", FEED).len();
        assert_eq!(q.run(ORDINARY).code, 0);
        assert!(!lock(q).exists() && state(q).is_null(), "{reason}");
        assert_eq!(fake.requests("GET", FEED).len(), feeds, "{reason}");
        assert!(unchanged(q), "{reason}");
    }
    assert!(fake.requests("GET", &asset_path(NEW)).is_empty());

    // The executable cargo built for these tests is such a copy. Only --check is asked of it.
    let mut built = Quark::bare();
    built.unset("QUARK_NO_UPDATE");
    built.set("QUARK_UPDATE_FEED", &format!("{}{FEED}", fake.url()));
    let v = built.run(&["update", "--check"]).json();
    assert_eq!(
        (&v["install"]["method"], &v["install"]["updates_itself"]),
        (&json!("source"), &json!(false)),
        "{v}"
    );
    assert_eq!(v["auto"]["reason"], "this copy was built from source");
}

/// Makes a directory read-only for as long as it lives, and writable again so it can be removed.
struct ReadOnly(PathBuf);

impl ReadOnly {
    fn new(dir: &Path) -> ReadOnly {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        ReadOnly(dir.to_path_buf())
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn a_release_binary_this_user_cannot_replace_is_left_alone() {
    // SAFETY: geteuid has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        // Root writes where it likes: there is no such directory to test with.
        return;
    }
    let fake = Fake::start();
    let good = tarball(NEW);
    publish(&fake, NEW, &good);
    let q = install_at(&fake, "system/bin/quark");
    let dir = q.exe.parent().unwrap().canonicalize().unwrap();
    let _read_only = ReadOnly::new(&dir);
    let reason = format!("{} cannot be written to by this user", dir.display());

    let v = q.run(&["update", "--check"]).json();
    assert_eq!(v["install"]["method"], "standalone");
    assert_eq!(v["install"]["updates_itself"], false);
    assert_eq!(v["install"]["reason"], reason.as_str());
    assert_eq!(v["auto"]["reason"], reason.as_str());

    let r = q.run(&["update"]);
    assert_eq!((r.code, r.stdout.as_str()), (1, ""), "{}", r.stderr);
    let e = r.error();
    assert_eq!(e["code"], "not_updated");
    assert_eq!(
        e["message"],
        format!("quark {NEW} is out, but {reason}, so this copy was not replaced.")
    );
    assert_eq!(
        e["hint"],
        format!(
            "Replace it yourself: curl -fsSL {}{} | sudo tar -xzf - -C {} quark",
            fake.url(),
            asset_path(NEW),
            dir.display()
        )
    );
    assert!(fake.requests("GET", &asset_path(NEW)).is_empty());

    // And no command tries by itself.
    std::fs::remove_file(update_dir(&q).join("state.json")).unwrap();
    let feeds = fake.requests("GET", FEED).len();
    assert_eq!(q.run(ORDINARY).code, 0);
    assert!(!lock(&q).exists() && state(&q).is_null());
    assert_eq!(fake.requests("GET", FEED).len(), feeds);
    assert!(unchanged(&q));
}

// ---------------------------------------------------------------------------------------------
// The check commands start by themselves
// ---------------------------------------------------------------------------------------------

#[test]
fn an_ordinary_command_starts_the_check_at_most_once_a_day() {
    let fake = Fake::start();
    publish(&fake, THIS, &tarball(THIS));
    let q = standalone(&fake);
    let feeds = || fake.requests("GET", FEED).len();
    // After a command that must not have started a check: none is running and none ran.
    let none_started = |why: &str, before: usize| {
        assert!(!lock(&q).exists(), "{why}");
        assert_eq!(feeds(), before, "{why}");
    };

    // The first command on this machine checks.
    assert_eq!(q.run(ORDINARY).code, 0);
    let s = settle(&q);
    assert_eq!(feeds(), 1);
    assert_eq!(
        (&s["outcome"], &s["latest"]),
        (&json!("current"), &json!(THIS))
    );
    let at: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(s["checked_at"].clone()).unwrap();
    assert!((chrono::Utc::now() - at).num_seconds().abs() < 120, "{s}");

    // The commands after it, the same day, do not.
    for _ in 0..3 {
        assert_eq!(q.run(ORDINARY).code, 0);
        none_started("checked a moment ago", 1);
    }
    checked_hours_ago(&q, 23);
    assert_eq!(q.run(ORDINARY).code, 0);
    none_started("checked 23 hours ago", 1);

    // Commands about the command itself never do, however long ago the last check was:
    // installers and shell startup files run them.
    checked_hours_ago(&q, 24 * 30);
    for args in [
        &["version", "--client"][..],
        &["completion", "bash"],
        &["update", "--auto", "on"],
        &["--version"],
        &["--help"],
        &["explain", "--help"],
        &["no-such-command"],
    ] {
        q.run(args);
        none_started(&format!("{args:?}"), 1);
    }

    // A day after the last check, the next command checks again.
    checked_hours_ago(&q, 25);
    assert_eq!(q.run(ORDINARY).code, 0);
    settle(&q);
    assert_eq!(feeds(), 2);
    assert_eq!(q.run(ORDINARY).code, 0);
    none_started("checked a moment ago, again", 2);

    // A last check in the future is a clock that was wrong, not a reason to stop checking.
    checked_hours_ago(&q, -24 * 365);
    assert_eq!(q.run(ORDINARY).code, 0);
    settle(&q);
    assert_eq!(feeds(), 3);

    // A record nobody can read is no record.
    write(&q.config_dir(), "update/state.json", "not json");
    assert_eq!(q.run(ORDINARY).code, 0);
    assert_eq!(settle(&q)["outcome"], "current");
    assert_eq!(feeds(), 4);

    // Looking by hand is not the day's check: it starts none, and does not put the next one off.
    checked_hours_ago(&q, 25);
    assert_eq!(q.run(&["update", "--check"]).code, 0);
    none_started("quark update --check asks the feed itself, once", 5);
    assert_eq!(q.run(ORDINARY).code, 0);
    settle(&q);
    assert_eq!(feeds(), 6);
    assert_eq!(q.run(ORDINARY).code, 0);
    none_started("checked a moment ago, after a look by hand", 6);
    assert!(unchanged(&q));
}

#[test]
fn commands_started_together_start_one_check() {
    let fake = Fake::start();
    // The feed takes its time, so the check is still running while the others start.
    fake.on(
        "GET",
        FEED,
        vec![Reply::ok(feed(&fake, THIS, &tarball(THIS))).delay(Duration::from_millis(1500))],
    );
    let q = standalone(&fake);
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| assert_eq!(q.run(ORDINARY).code, 0));
        }
    });
    assert_eq!(settle(&q)["outcome"], "current");
    assert_eq!(fake.requests("GET", FEED).len(), 1);
}

#[test]
fn a_lock_left_by_a_check_that_died_is_taken_over() {
    let fake = Fake::start();
    publish(&fake, THIS, &tarball(THIS));
    let q = standalone(&fake);

    // A check is running: this command starts no second one, and leaves the lock alone.
    write(&q.config_dir(), "update/lock", "a check that is running");
    assert_eq!(q.run(ORDINARY).code, 0);
    assert!(fake.seen().is_empty());
    assert_eq!(
        std::fs::read_to_string(lock(&q)).unwrap(),
        "a check that is running"
    );

    // Two hours on, that check is not running any more, whatever its lock says.
    let two_hours_ago = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
    std::fs::File::options()
        .write(true)
        .open(lock(&q))
        .unwrap()
        .set_modified(two_hours_ago)
        .unwrap();
    assert_eq!(q.run(ORDINARY).code, 0);
    assert_eq!(settle(&q)["outcome"], "current");
    assert_eq!(fake.requests("GET", FEED).len(), 1);
}

#[test]
fn the_off_switches_stop_the_automatic_check() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let mut q = standalone(&fake);
    let never = |q: &Quark, why: &str| {
        let r = q.run(ORDINARY);
        assert_eq!((r.code, r.stderr.as_str()), (0, ""), "{why}");
        assert!(!lock(q).exists() && state(q).is_null(), "{why}");
        assert!(fake.seen().is_empty(), "{why}: {:?}", fake.seen());
        assert!(unchanged(q), "{why}");
    };

    for value in ["1", "true", "yes"] {
        q.set("QUARK_NO_UPDATE", value);
        never(&q, &format!("QUARK_NO_UPDATE={value}"));
    }
    q.unset("QUARK_NO_UPDATE");
    for value in ["true", "1"] {
        q.set("CI", value);
        never(&q, &format!("CI={value}"));
    }
    q.unset("CI");
    assert_eq!(q.run(&["update", "--auto", "off"]).code, 0);
    never(&q, "quark update --auto off");

    // Back on, with both variables saying no: the check happens, and the update with it.
    assert_eq!(q.run(&["update", "--auto", "on"]).code, 0);
    q.set("QUARK_NO_UPDATE", "0").set("CI", "");
    assert_eq!(q.run(ORDINARY).code, 0);
    assert_eq!(settle(&q)["outcome"], "updated");
    assert_eq!(says(&q.exe), format!("quark {NEW}\n"));
}

#[test]
fn the_command_that_starts_the_check_prints_only_its_own_output() {
    let fake = Fake::start();
    let new = tarball(NEW);
    // The feed takes two seconds to answer: the command is long done by then.
    fake.on(
        "GET",
        FEED,
        vec![Reply::ok(feed(&fake, NEW, &new)).delay(Duration::from_secs(2))],
    );
    fake.on("GET", &asset_path(NEW), vec![Reply::bytes(200, new)]);
    let mut q = standalone(&fake);

    q.set("QUARK_NO_UPDATE", "1");
    let plain = q.run(ORDINARY);
    assert!(!lock(&q).exists());
    q.unset("QUARK_NO_UPDATE");
    let checking = q.run(ORDINARY);

    // It came back, pipes closed, while its check was still waiting for the feed.
    assert!(lock(&q).exists(), "a check was started");
    let s = state(&q);
    assert!(
        s["checked_at"].is_string() || s.is_null(),
        "the check has not got anywhere yet: {s}"
    );
    assert!(s["outcome"].is_null(), "the check has not ended: {s}");
    assert!(unchanged(&q));
    // And it printed what it prints without one, to the byte, and nothing else.
    assert_eq!(checking.code, 0);
    assert!(!plain.stdout.is_empty());
    assert_eq!(checking.stdout, plain.stdout);
    assert_eq!((plain.stderr.as_str(), checking.stderr.as_str()), ("", ""));

    // The check goes on by itself: it installs the release and leaves word for a person.
    let s = settle(&q);
    assert_eq!(
        (&s["outcome"], &s["latest"]),
        (&json!("updated"), &json!(NEW)),
        "{s}"
    );
    assert_eq!(says(&q.exe), format!("quark {NEW}\n"));
    assert_eq!(notice(&q), json!({"from": THIS, "to": NEW}));
    assert_eq!(files_in(q.exe.parent().unwrap()), ["quark"]);
    assert_eq!(fake.requests("GET", FEED).len(), 1);
    assert_eq!(fake.requests("GET", &asset_path(NEW)).len(), 1);
}

#[test]
fn the_background_check_never_prints() {
    let fake = Fake::start();
    let mut q = standalone(&fake);
    const TOKEN: &str = "the-token-of-this-test";
    // As a command starts it: under a lock, holding the lock's token.
    let background = |q: &mut Quark, what: &str| {
        write(&q.config_dir(), "update/lock", TOKEN);
        q.set("QUARK_UPDATE_LOCK", TOKEN);
        let r = q.run(&["update", "--background"]);
        assert_eq!(
            (r.code, r.stdout.as_str(), r.stderr.as_str()),
            (0, "", ""),
            "{what}"
        );
        assert!(!lock(q).exists(), "{what}: the lock is given back");
        state(q)
    };

    // A feed that is not one.
    fake.on("GET", FEED, vec![Reply::text(200, "<html>Sign in</html>")]);
    let s = background(&mut q, "a bad feed");
    assert_eq!(s["outcome"], "failed", "{s}");
    assert!(
        s["detail"].as_str().unwrap().contains("it is not JSON"),
        "{s}"
    );
    assert!(s["checked_at"].is_string(), "{s}");

    // A download that is not what the release names.
    let good = tarball(NEW);
    let mut wrong = feed(&fake, NEW, &good);
    wrong["assets"][target()]["sha256"] = json!(sha256(b"something else"));
    fake.ok("GET", FEED, wrong);
    fake.on(
        "GET",
        &asset_path(NEW),
        vec![Reply::bytes(200, good.clone())],
    );
    let s = background(&mut q, "a wrong download");
    assert_eq!(
        (&s["outcome"], &s["latest"]),
        (&json!("failed"), &json!(NEW)),
        "{s}"
    );
    assert!(s["detail"].as_str().unwrap().contains("has SHA-256"), "{s}");
    assert!(unchanged(&q) && notice(&q).is_null());
    assert_eq!(files_in(q.exe.parent().unwrap()), ["quark"]);

    // Nothing newer.
    publish(&fake, THIS, &tarball(THIS));
    let s = background(&mut q, "nothing newer");
    assert_eq!(
        (&s["outcome"], &s["latest"]),
        (&json!("current"), &json!(THIS)),
        "{s}"
    );
    assert!(s.get("detail").is_none(), "{s}");
    assert!(unchanged(&q) && notice(&q).is_null());

    // Run by a person, without the lock a command takes first: it does nothing at all.
    let before = fake.seen().len();
    q.unset("QUARK_UPDATE_LOCK");
    let r = q.run(&["update", "--background"]);
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (0, "", ""));
    // Nor under a lock that is another check's, which stays that check's.
    write(&q.config_dir(), "update/lock", "another check's token");
    q.set("QUARK_UPDATE_LOCK", TOKEN);
    let r = q.run(&["update", "--background"]);
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (0, "", ""));
    assert_eq!(
        std::fs::read_to_string(lock(&q)).unwrap(),
        "another check's token"
    );
    assert_eq!(fake.seen().len(), before);
    // Nor when automatic updates are off: the check asks again, having been started or not.
    q.set("CI", "true");
    background(&mut q, "CI is set");
    assert_eq!(fake.seen().len(), before);
    q.unset("CI");

    // A newer release: installed, with a notice for the next command at a terminal.
    publish(&fake, NEW, &good);
    let s = background(&mut q, "a newer release");
    assert_eq!(
        (&s["outcome"], &s["latest"]),
        (&json!("updated"), &json!(NEW)),
        "{s}"
    );
    assert_eq!(says(&q.exe), format!("quark {NEW}\n"));
    assert_eq!(notice(&q), json!({"from": THIS, "to": NEW}));
}

// ---------------------------------------------------------------------------------------------
// Homebrew
// ---------------------------------------------------------------------------------------------

/// A `brew` that writes down how it was called and does what its prefix is set up for: fails
/// when `fails-<command>` is there, and on `upgrade` installs the new keg when the tap has it
/// (`tap-is-current`).
const BREW: &str = r#"#!/bin/sh
prefix=$(cd "$(dirname "$0")/.." && pwd)
printf '%s|no_auto_update=%s|no_ask=%s|git_prompt=%s\n' "$*" \
    "${HOMEBREW_NO_AUTO_UPDATE-unset}" "${HOMEBREW_NO_ASK-unset}" "${GIT_TERMINAL_PROMPT-unset}" \
    >> "$prefix/brew.log"
echo "brew: $1"
if [ -e "$prefix/fails-$1" ]; then
    echo "brew: $1 failed" >&2
    exit 1
fi
if [ "$1" = upgrade ] && [ -e "$prefix/tap-is-current" ]; then
    keg="$prefix/Cellar/quark/9.9.9"
    mkdir -p "$keg/bin"
    printf '#!/bin/sh\necho "quark 9.9.9"\n' > "$keg/bin/quark"
    chmod 755 "$keg/bin/quark"
    rm -f "$prefix/opt/quark"
    ln -s ../Cellar/quark/9.9.9 "$prefix/opt/quark"
fi
exit 0
"#;

/// The command as Homebrew installs it, in a prefix of its own: a keg in the Cellar, linked
/// into `bin` and `opt`, with [`BREW`] as its `brew`. People run the link in `bin`.
fn brewed(fake: &Fake) -> Quark {
    let mut q = install_at(fake, &format!("brew/Cellar/quark/{THIS}/bin/quark"));
    let prefix = q.path("brew");
    for dir in ["bin", "opt"] {
        std::fs::create_dir_all(prefix.join(dir)).unwrap();
    }
    std::os::unix::fs::symlink(
        format!("../Cellar/quark/{THIS}/bin/quark"),
        prefix.join("bin/quark"),
    )
    .unwrap();
    std::os::unix::fs::symlink(format!("../Cellar/quark/{THIS}"), prefix.join("opt/quark"))
        .unwrap();
    script(&prefix.join("bin/brew"), BREW);
    q.exe = prefix.join("bin/quark");
    // Another Homebrew, first on PATH: not the one this copy belongs to, and never to be run.
    script(
        &q.path("elsewhere/bin/brew"),
        "#!/bin/sh\ntouch \"$(dirname \"$0\")/ran\"\n",
    );
    let path = format!(
        "{}:/usr/bin:/bin:/usr/sbin:/sbin",
        q.path("elsewhere/bin").display()
    );
    q.set("PATH", &path);
    q
}

/// How the fake `brew` of a prefix was called, a line per call.
fn brew_log(q: &Quark) -> Vec<String> {
    std::fs::read_to_string(q.path("brew/brew.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn a_homebrew_installation_is_upgraded_by_homebrew() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let q = brewed(&fake);
    let keg = q.path(&format!("brew/Cellar/quark/{THIS}/bin/quark"));
    write(q.home.path(), "brew/tap-is-current", "");

    let v = q.run(&["update", "--check"]).json();
    assert_eq!(
        v["install"],
        json!({
            "method": "homebrew",
            "path": keg.canonicalize().unwrap(),
            "updates_itself": true,
            "reason": null,
        })
    );
    assert_eq!(v["auto"]["enabled"], true);
    assert!(brew_log(&q).is_empty(), "--check runs nothing");

    let r = q.run(&["update"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    // Homebrew's own words go to stderr; stdout is the result and nothing else.
    assert_eq!(
        r.json(),
        json!({"updated": true, "previous": THIS, "current": NEW, "latest": NEW})
    );
    assert_eq!(r.stderr, "brew: update\nbrew: upgrade\n");
    // The tap is brought up to date first, outright; then the one formula, named in full, with
    // nothing fetched a second time and nothing that could stop for an answer.
    assert_eq!(
        brew_log(&q),
        [
            "update|no_auto_update=unset|no_ask=1|git_prompt=0",
            "upgrade breezyindustries/quark/quark|no_auto_update=1|no_ask=1|git_prompt=0",
        ]
    );
    assert_eq!(state(&q)["outcome"], "updated");
    // Nothing was downloaded by quark, and the keg was Homebrew's to replace, not quark's.
    assert!(fake.requests("GET", &asset_path(NEW)).is_empty());
    assert_eq!(
        std::fs::read(&keg).unwrap(),
        std::fs::read(env!("CARGO_BIN_EXE_quark")).unwrap()
    );
    assert!(!q.path("elsewhere/bin/ran").exists());
}

/// A tap keeps its name when its repository moves to another owner, and Homebrew refuses the
/// name of a tap it does not have.
#[test]
fn a_homebrew_installation_is_upgraded_from_the_tap_it_came_from() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let q = brewed(&fake);
    write(q.home.path(), "brew/tap-is-current", "");
    write(
        q.home.path(),
        &format!("brew/Cellar/quark/{THIS}/INSTALL_RECEIPT.json"),
        r#"{"source": {"tap": "ada/quark", "spec": "stable"}}"#,
    );
    let r = q.run(&["update"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        brew_log(&q),
        [
            "update|no_auto_update=unset|no_ask=1|git_prompt=0",
            "upgrade ada/quark/quark|no_auto_update=1|no_ask=1|git_prompt=0",
        ]
    );
}

#[test]
fn a_homebrew_upgrade_that_does_not_get_there_says_why() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let q = brewed(&fake);
    let prefix = q.path("brew").canonicalize().unwrap();

    // The release is out and the tap does not have it yet: Homebrew upgrades to what it has.
    let r = q.run(&["update"]);
    assert_eq!((r.code, r.stdout.as_str()), (4, ""), "{}", r.stderr);
    let e = r.error();
    assert_eq!(e["code"], "unavailable");
    assert_eq!(
        e["message"],
        format!(
            "quark {NEW} is out, but Homebrew still has {THIS}: its tap follows a release within the hour."
        )
    );
    assert_eq!(e["hint"], "Try again later.");
    assert_eq!(brew_log(&q).len(), 2);
    let s = state(&q);
    assert_eq!(
        (&s["outcome"], &s["latest"]),
        (&json!("available"), &json!(NEW))
    );

    // Homebrew fails: its own message is on stderr, and quark says which step it was.
    for (step, what) in [
        ("update", "update itself and its taps"),
        ("upgrade", "upgrade quark"),
    ] {
        let marker = write(q.home.path(), &format!("brew/fails-{step}"), "");
        let r = q.run(&["update"]);
        assert_eq!((r.code, r.stdout.as_str()), (1, ""), "{}", r.stderr);
        assert!(
            r.stderr.contains(&format!("brew: {step} failed\n")),
            "{}",
            r.stderr
        );
        let e = r.error();
        assert_eq!(e["code"], "local_failure");
        assert!(
            e["message"]
                .as_str()
                .unwrap()
                .starts_with(&format!("Homebrew could not {what}: brew ended with ")),
            "{e}"
        );
        assert_eq!(
            e["hint"],
            "Run it yourself to see why: brew update && brew upgrade breezyindustries/quark/quark"
        );
        assert_eq!(state(&q)["outcome"], "failed");
        std::fs::remove_file(marker).unwrap();
    }

    // No brew where this copy's Homebrew keeps it: quark runs no other, and says what to run.
    std::fs::remove_file(q.path("brew/bin/brew")).unwrap();
    let missing = format!(
        "Homebrew's brew is not at {}",
        prefix.join("bin/brew").display()
    );
    let v = q.run(&["update", "--check"]).json();
    assert_eq!(v["install"]["method"], "homebrew");
    assert_eq!(v["install"]["updates_itself"], false);
    assert_eq!(v["install"]["reason"], missing.as_str());
    assert_eq!(v["auto"]["reason"], missing.as_str());
    let r = q.run(&["update"]);
    assert_eq!(r.code, 1, "{}", r.stderr);
    let e = r.error();
    assert_eq!(e["code"], "not_updated");
    assert_eq!(e["message"], format!("quark {NEW} is out, but {missing}."));
    assert_eq!(
        e["hint"],
        "Run: brew update && brew upgrade breezyindustries/quark/quark"
    );
    assert!(
        !q.path("elsewhere/bin/ran").exists(),
        "the brew on PATH is not this copy's"
    );
}

#[test]
fn a_homebrew_installation_updates_itself_in_the_background() {
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let mut q = brewed(&fake);
    write(q.home.path(), "brew/tap-is-current", "");

    // Homebrew's own switch for updating by itself counts here too.
    q.set("HOMEBREW_NO_AUTO_UPDATE", "1");
    assert_eq!(
        q.run(&["update", "--check"]).json()["auto"],
        json!({"enabled": false, "setting": true, "reason": "HOMEBREW_NO_AUTO_UPDATE is set"})
    );
    std::fs::remove_file(update_dir(&q).join("state.json")).unwrap();
    let feeds = fake.requests("GET", FEED).len();
    let r = q.run(ORDINARY);
    assert_eq!((r.code, r.stderr.as_str()), (0, ""));
    assert!(!lock(&q).exists() && state(&q).is_null());
    assert_eq!(fake.requests("GET", FEED).len(), feeds);
    assert!(brew_log(&q).is_empty());

    // Without it, a command starts the check, and the check has Homebrew do the upgrade.
    q.unset("HOMEBREW_NO_AUTO_UPDATE");
    let plain = {
        q.set("QUARK_NO_UPDATE", "1");
        let r = q.run(ORDINARY);
        q.unset("QUARK_NO_UPDATE");
        r
    };
    let r = q.run(ORDINARY);
    assert_eq!(
        (r.code, r.stdout.as_str(), r.stderr.as_str()),
        (0, plain.stdout.as_str(), ""),
        "Homebrew's output is not this command's"
    );
    let s = settle(&q);
    assert_eq!(
        (&s["outcome"], &s["latest"]),
        (&json!("updated"), &json!(NEW)),
        "{s}"
    );
    assert_eq!(
        brew_log(&q),
        [
            "update|no_auto_update=unset|no_ask=1|git_prompt=0",
            "upgrade breezyindustries/quark/quark|no_auto_update=1|no_ask=1|git_prompt=0",
        ]
    );
    assert_eq!(notice(&q), json!({"from": THIS, "to": NEW}));
    assert_eq!(
        says(&q.path("brew/opt/quark/bin/quark")),
        format!("quark {NEW}\n")
    );
    assert!(fake.requests("GET", &asset_path(NEW)).is_empty());
    assert!(!q.path("elsewhere/bin/ran").exists());

    // By hand, Homebrew's switch stops nothing: the person asked.
    let fake = Fake::start();
    publish(&fake, NEW, &tarball(NEW));
    let mut q = brewed(&fake);
    write(q.home.path(), "brew/tap-is-current", "");
    q.set("HOMEBREW_NO_AUTO_UPDATE", "1");
    assert_eq!(q.run(&["update"]).json()["updated"], true);
    assert_eq!(
        brew_log(&q),
        [
            "update|no_auto_update=1|no_ask=1|git_prompt=0",
            "upgrade breezyindustries/quark/quark|no_auto_update=1|no_ask=1|git_prompt=0",
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// quark version and quark doctor
// ---------------------------------------------------------------------------------------------

#[test]
fn version_and_doctor_say_when_a_newer_release_is_known() {
    let fake = Fake::start();
    fake.on("GET", "/healthz", vec![Reply::text(200, "ok")]);
    fake.ok("GET", "/info", info());
    fake.ok("GET", "/auth/me", me("ada", &["read", "write", "registry"]));
    let mut q = Quark::new(&fake);
    q.set("QUARK_UPDATE_FEED", &format!("{}{FEED}", fake.url()));
    let update_check = |q: &Quark| {
        let r = q.run(&["doctor"]);
        assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
        let v = r.json();
        assert_eq!(v["ok"], true);
        let checks = v["checks"].as_array().unwrap();
        assert_eq!(checks.last().unwrap()["name"], "update", "{v}");
        checks.last().unwrap().clone()
    };
    let known = |latest: &str| {
        write(
            &q.config_dir(),
            "update/state.json",
            &json!({"checked_at": chrono::Utc::now(), "latest": latest, "outcome": "available"})
                .to_string(),
        );
    };

    // Nothing is known before a check.
    assert_eq!(
        q.run(&["version", "--client"]).json()["update"],
        Value::Null
    );
    assert_eq!(
        update_check(&q),
        json!({
            "name": "update",
            "status": "ok",
            "message": format!("No newer release than {THIS} is known. Automatic updates are off: QUARK_NO_UPDATE is set."),
            "hint": null,
        })
    );

    // The last check saw a newer release.
    known(NEW);
    let v = q.run(&["version"]).json();
    assert_eq!(v["update"], json!({"latest": NEW}));
    assert_eq!(v["client"]["version"], THIS);
    assert_eq!(v["server"]["version"], THIS);
    let rows = squeezed(&q.run(&["version", "--client", "-o", "table"]).stdout);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[1], format!("update: {NEW} is out: run quark update"));
    assert_eq!(
        update_check(&q),
        json!({
            "name": "update",
            "status": "warn",
            "message": format!("quark {NEW} is out; this is {THIS}."),
            "hint": "Run quark update.",
        })
    );
    let table = q.run(&["doctor", "-o", "table"]).stdout;
    assert!(
        table.contains(&format!("warn  update    quark {NEW} is out; this is {THIS}.\n                Run quark update.\n")),
        "{table}"
    );

    // What it saw is this version, or an older one, or nothing a version can be.
    for latest in [THIS, "0.0.1", "soon"] {
        known(latest);
        assert_eq!(
            q.run(&["version", "--client"]).json()["update"],
            Value::Null,
            "{latest}"
        );
        assert_eq!(update_check(&q)["status"], "ok", "{latest}");
        let rows = squeezed(&q.run(&["version", "--client", "-o", "table"]).stdout);
        assert_eq!(rows.len(), 1, "{latest}: {rows:?}");
    }

    // Neither command asks anyone: they read what the last check wrote.
    assert!(fake.requests("GET", FEED).is_empty());
}
