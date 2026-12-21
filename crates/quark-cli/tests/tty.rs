//! On a terminal the command is for a person: tables with colour, relative times, and questions
//! before destructive actions. These tests give it a real pseudo-terminal.

#![cfg(unix)]

mod support;

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use support::{Fake, Quark, job, page};

const JOB: &str = "j-4kz7n2qf8m";

/// A pseudo-terminal: the controlling side and the side the command gets.
fn pty() -> (File, File) {
    let (mut master, mut slave) = (0, 0);
    let mut size = libc::winsize {
        ws_row: 40,
        ws_col: 160,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // The window size is `*mut` on macOS and `*const` on Linux; a raw pointer suits both.
    let size_ptr: *mut libc::winsize = &mut size;
    // SAFETY: openpty writes two fresh descriptors we then own; the name buffer may be null and
    // the terminal settings default when null.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            size_ptr,
        )
    };
    assert_eq!(rc, 0, "openpty failed");
    // SAFETY: both descriptors were just opened for us and nothing else owns them.
    unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) }
}

/// Runs the binary on a terminal, answering `input` once `prompt` appears. Returns everything the
/// terminal showed and the exit status.
fn run_on_tty(q: &Quark, args: &[&str], prompt: Option<(&str, &str)>) -> (String, i32) {
    let (mut master, slave) = pty();
    let mut cmd = Command::new(&q.exe);
    cmd.args(args).env_clear().current_dir(q.home.path());
    for (k, v) in &q.env {
        cmd.env(k, v);
    }
    cmd.env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    let mut child = cmd.spawn().unwrap();
    drop(cmd);

    let mut reader = master.try_clone().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        // The read fails (EIO) once the command has exited and closed the terminal.
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut seen = Vec::new();
    let mut answered = prompt.is_none();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(50)) {
            seen.extend(chunk);
        }
        if !answered
            && let Some((p, answer)) = prompt
            && String::from_utf8_lossy(&seen).contains(p)
        {
            master.write_all(answer.as_bytes()).unwrap();
            answered = true;
        }
        if let Some(status) = child.try_wait().unwrap() {
            // Collect what is still in flight.
            while let Ok(chunk) = rx.recv_timeout(Duration::from_millis(200)) {
                seen.extend(chunk);
            }
            return (
                String::from_utf8_lossy(&seen).to_string(),
                status.code().unwrap_or(-1),
            );
        }
        assert!(
            Instant::now() < deadline,
            "the command did not finish:\n{}",
            String::from_utf8_lossy(&seen)
        );
    }
}

#[test]
fn a_terminal_gets_a_coloured_table_with_relative_times() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(
            vec![
                job(JOB, "train", "running"),
                job("j-7hd2k9xw3p", "prep", "failed"),
            ],
            None,
        ),
    );
    let q = Quark::new(&fake);
    let (out, code) = run_on_tty(&q, &["job", "list"], None);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("ID") && out.contains("STATE") && out.contains("train"),
        "{out}"
    );
    assert!(out.contains("\x1b["), "colour on a terminal: {out:?}");
    assert!(out.contains(" ago"), "relative times: {out}");
    // A terminal gets one screenful unless --limit says otherwise.
    assert_eq!(
        fake.requests("GET", "/jobs")[0].param("limit").as_deref(),
        Some("50")
    );

    let mut plain = Quark::new(&fake);
    plain.set("NO_COLOR", "1");
    let (out, _) = run_on_tty(&plain, &["job", "list"], None);
    assert!(
        !out.contains("\x1b[3"),
        "NO_COLOR turns colour off: {out:?}"
    );
}

#[test]
fn a_person_is_asked_before_a_destructive_action() {
    let fake = Fake::start();
    fake.ok(
        "POST",
        &format!("/jobs/{JOB}/cancel"),
        job(JOB, "train", "cancelled"),
    );
    let q = Quark::new(&fake);

    let (out, code) = run_on_tty(&q, &["job", "cancel", JOB], Some(("[y/N]", "n\n")));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Nothing was changed"), "{out}");
    assert!(
        fake.requests("POST", &format!("/jobs/{JOB}/cancel"))
            .is_empty()
    );

    let (out, code) = run_on_tty(&q, &["job", "cancel", JOB], Some(("[y/N]", "y\n")));
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        fake.requests("POST", &format!("/jobs/{JOB}/cancel")).len(),
        1
    );
}

#[test]
fn json_on_a_terminal_is_still_json() {
    let fake = Fake::start();
    fake.ok("GET", "/queue", json!([]));
    let (out, code) = run_on_tty(&Quark::new(&fake), &["queue", "--json"], None);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "[]");
}

#[test]
fn an_update_in_the_background_is_announced_once_to_a_person() {
    let this = env!("CARGO_PKG_VERSION");
    let q = Quark::bare();
    let notice = q.config_dir().join("update/notice.json");
    // What a background update leaves behind.
    let leave = |to: &str| {
        support::write(
            &q.config_dir(),
            "update/notice.json",
            &json!({"from": "0.1.9", "to": to}).to_string(),
        );
    };
    let line = format!("quark updated itself: 0.1.9 -> {this}.");

    // Through a pipe nothing is said: the notice waits for a person.
    leave(this);
    let r = q.run(&["explain", "exit-codes"]);
    assert_eq!((r.code, r.stderr.as_str()), (0, ""));
    assert!(!r.stdout.contains("updated itself"), "{}", r.stdout);
    assert!(notice.exists());

    // Nor by the commands installers and shell startup files run, even at a terminal.
    for args in [&["version", "--client"][..], &["completion", "zsh"]] {
        let (out, code) = run_on_tty(&q, args, None);
        assert_eq!(code, 0, "{out}");
        assert!(!out.contains("updated itself"), "{args:?}: {out}");
        assert!(notice.exists(), "{args:?}");
    }

    // The next command at a terminal says it, before its own output, once.
    let (out, code) = run_on_tty(&q, &["explain", "exit-codes"], None);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with(&line), "{out}");
    assert_eq!(out.matches("updated itself").count(), 1, "{out}");
    assert!(!notice.exists());
    let (out, _) = run_on_tty(&q, &["explain", "exit-codes"], None);
    assert!(!out.contains("updated itself"), "{out}");

    // A notice about a newer version than this one is another copy's to announce.
    leave("99.0.0");
    let (out, _) = run_on_tty(&q, &["explain", "exit-codes"], None);
    assert!(!out.contains("updated itself"), "{out}");
    assert!(notice.exists());
    // One about a version this copy has left behind is out of date, and so is one nobody
    // can read.
    leave("0.0.1");
    let (out, _) = run_on_tty(&q, &["explain", "exit-codes"], None);
    assert!(!out.contains("updated itself"), "{out}");
    assert!(!notice.exists());
    support::write(&q.config_dir(), "update/notice.json", "not json");
    let (out, code) = run_on_tty(&q, &["explain", "exit-codes"], None);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("updated itself"), "{out}");
    assert!(!notice.exists());
}
