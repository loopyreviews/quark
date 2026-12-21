//! The `quark` binary against a fake API: the requests it sends, what it prints for people and
//! for programs, how it fails, retries, waits and pages.

mod support;

use std::time::{Duration, Instant};

use quark_model::{ErrorCode, exit};
use serde_json::{Value, json};
use support::{Fake, Quark, Reply, Run, estimate, info, job, me, page};

const JOB: &str = "j-4kz7n2qf8m";
const OTHER: &str = "j-7hd2k9xw3p";

// ---------------------------------------------------------------------------------------------
// Requests, headers, output formats
// ---------------------------------------------------------------------------------------------

#[test]
fn lists_page_through_everything_off_a_terminal() {
    let fake = Fake::start();
    fake.on(
        "GET",
        "/jobs",
        vec![
            Reply::ok(page(
                vec![
                    job(JOB, "train", "running"),
                    job(OTHER, "prep", "succeeded"),
                ],
                Some("c1"),
            )),
            Reply::ok(page(vec![job("j-2mf8q1zr6t", "eval", "queued")], None)),
        ],
    );
    let r = Quark::new(&fake).run(&["job", "list"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v = r.json();
    assert_eq!(v["items"].as_array().unwrap().len(), 3);
    assert!(v.get("next_cursor").is_none());
    let seen = fake.requests("GET", "/jobs");
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].param("cursor"), None);
    assert_eq!(seen[1].param("cursor").as_deref(), Some("c1"));
    // Every request carries the token and says which version sent it.
    assert_eq!(
        seen[0].header("authorization"),
        Some("Bearer qk_test_token")
    );
    assert!(
        seen[0]
            .header("user-agent")
            .unwrap()
            .starts_with(&format!("quark/{}", env!("CARGO_PKG_VERSION")))
    );
    assert_eq!(
        seen[0].header("x-quark-agent"),
        None,
        "no agent in a clean environment"
    );
}

#[test]
fn limit_caps_a_list_and_returns_the_cursor() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(
            vec![job(JOB, "train", "running"), job(OTHER, "prep", "queued")],
            Some("c2"),
        ),
    );
    let r = Quark::new(&fake).run(&["jobs", "--limit", "2", "--state", "active"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v = r.json();
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    assert_eq!(v["next_cursor"], "c2");
    let seen = fake.requests("GET", "/jobs");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].param("limit").as_deref(), Some("2"));
    assert_eq!(seen[0].param("state").as_deref(), Some("active"));
}

#[test]
fn tables_yaml_and_names() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(
            vec![job(JOB, "train", "running"), job(OTHER, "prep", "failed")],
            None,
        ),
    );
    let q = Quark::new(&fake);

    let t = q.run(&["job", "list", "-o", "table"]);
    assert_eq!(t.code, 0, "{}", t.stderr);
    let first = t.stdout.lines().next().unwrap();
    assert!(
        first.starts_with("ID") && first.contains("STATE"),
        "{}",
        t.stdout
    );
    assert!(t.stdout.contains(JOB) && t.stdout.contains("train") && t.stdout.contains("failed"));
    assert!(
        !t.stdout.contains('\x1b'),
        "no colour when stdout is not a terminal"
    );

    let y = q.run(&["job", "list", "-o", "yaml"]);
    assert!(
        y.stdout.contains("items:") && y.stdout.contains(&format!("id: {JOB}")),
        "{}",
        y.stdout
    );

    let n = q.run(&["job", "list", "-o", "name"]);
    assert_eq!(n.stdout, format!("{JOB}\n{OTHER}\n"));
}

#[test]
fn json_flag_wins_over_output() {
    let fake = Fake::start();
    fake.ok("GET", "/queue", json!([]));
    let r = Quark::new(&fake).run(&["queue", "-o", "table", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json(), json!([]));
}

#[test]
fn agent_header_is_detected_and_can_be_named() {
    let fake = Fake::start();
    fake.ok("GET", "/queue", json!([]));
    let mut q = Quark::new(&fake);
    q.set("CLAUDECODE", "1");
    assert_eq!(q.run(&["queue"]).code, 0);
    q.unset("CLAUDECODE").set("CODEX_SANDBOX", "seatbelt");
    assert_eq!(q.run(&["queue"]).code, 0);
    q.set("QUARK_AGENT", "muse");
    assert_eq!(q.run(&["queue"]).code, 0);
    assert_eq!(q.run(&["queue", "--agent", "my-bot"]).code, 0);
    let agents: Vec<Option<String>> = fake
        .requests("GET", "/queue")
        .iter()
        .map(|s| s.header("x-quark-agent").map(str::to_string))
        .collect();
    assert_eq!(
        agents,
        vec![
            Some("claude".into()),
            Some("codex".into()),
            Some("muse".into()),
            Some("my-bot".into())
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Submitting: specs, idempotency, retries, dry runs
// ---------------------------------------------------------------------------------------------

#[test]
fn submit_sends_the_spec_with_an_idempotency_key() {
    let fake = Fake::start();
    fake.ok("POST", "/jobs", job(JOB, "train", "queued"));
    let r = Quark::new(&fake).run(&[
        "job",
        "submit",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "4",
        "--memory",
        "16Gi",
        "--gpu",
        "1",
        "--priority",
        "high",
        "--max-runtime",
        "2h",
        "--env",
        "EPOCHS=10",
        "--secret",
        "hf-token:HF_TOKEN",
        "--volume",
        "data:/data:50Gi",
        "--label",
        "team=vision",
        "--",
        "python",
        "train.py",
        "--epochs",
        "10",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["id"], JOB);
    let seen = fake.requests("POST", "/jobs");
    assert_eq!(seen.len(), 1);
    let key = seen[0].header("idempotency-key").unwrap();
    assert!(key.starts_with("quark-") && key.len() > 20, "{key}");
    assert_eq!(seen[0].param("dry_run"), None);
    let spec = seen[0].json();
    assert_eq!(spec["name"], "train");
    assert_eq!(spec["image"], "ada/train:1");
    assert_eq!(
        spec["command"],
        json!(["python", "train.py", "--epochs", "10"])
    );
    assert_eq!(spec["resources"]["memory"], "16Gi");
    assert_eq!(spec["resources"]["gpu"], 1);
    assert_eq!(spec["priority"], "high");
    assert_eq!(spec["max_runtime"], 7200);
    assert_eq!(spec["env"]["EPOCHS"], "10");
    assert_eq!(
        spec["secrets"],
        json!([{"name": "hf-token", "env": "HF_TOKEN"}])
    );
    assert_eq!(spec["volumes"][0]["path"], "/data");
    assert_eq!(spec["labels"]["team"], "vision");
}

#[test]
fn a_spec_file_and_flags_merge() {
    let fake = Fake::start();
    fake.ok("POST", "/jobs", job(JOB, "train", "queued"));
    let q = Quark::new(&fake);
    let file = support::write(
        q.home.path(),
        "train.yaml",
        "name: train\nimage: ada/train:1\nresources: {cpu: \"2\", memory: 8Gi}\nenv: {A: \"1\"}\npriority: low\n",
    );
    let r = q.run(&[
        "job",
        "submit",
        "-f",
        file.to_str().unwrap(),
        "--cpu",
        "4",
        "--env",
        "B=2",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let spec = fake.requests("POST", "/jobs")[0].json();
    assert_eq!(spec["resources"]["cpu"], "4");
    assert_eq!(spec["resources"]["memory"], "8Gi");
    assert_eq!(spec["env"], json!({"A": "1", "B": "2"}));
    assert_eq!(spec["priority"], "low");
}

#[test]
fn an_invalid_spec_is_refused_before_anything_is_sent() {
    let fake = Fake::start();
    let q = Quark::new(&fake);
    let r = q.run(&["job", "submit", "--name", "train", "--image", "ada/train:1"]);
    assert_eq!(r.code, exit::USAGE);
    let e = r.error();
    assert!(
        e["code"] == "validation_failed" || e["code"] == "invalid_request",
        "{e}"
    );
    assert!(e.to_string().contains("cpu"), "{e}");
    assert!(fake.seen().is_empty());

    let bad = support::write(
        q.home.path(),
        "bad.yaml",
        "name: train\nimage: x\nresources: {cpu: \"1\", memory: 1Gi}\nnope: 1\n",
    );
    let r = q.run(&["job", "submit", "-f", bad.to_str().unwrap()]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    assert!(r.stderr.contains("nope"), "{}", r.stderr);
}

#[test]
fn retries_reuse_the_key_and_honour_retry_after() {
    let fake = Fake::start();
    fake.on(
        "POST",
        "/jobs",
        vec![
            Reply::error(503, "unavailable", "The store is busy.").header("Retry-After", "1"),
            Reply::error(429, "rate_limited", "Slow down."),
            Reply::ok(job(JOB, "train", "queued")),
        ],
    );
    let start = Instant::now();
    let r = Quark::new(&fake).run(&[
        "job",
        "submit",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        start.elapsed() >= Duration::from_millis(950),
        "Retry-After was not honoured"
    );
    let keys: Vec<String> = fake
        .requests("POST", "/jobs")
        .iter()
        .map(|s| s.header("idempotency-key").unwrap().to_string())
        .collect();
    assert_eq!(keys.len(), 3);
    assert!(keys.iter().all(|k| *k == keys[0]), "{keys:?}");
}

#[test]
fn an_explicit_idempotency_key_is_sent_as_given() {
    let fake = Fake::start();
    fake.ok("POST", "/jobs", job(JOB, "train", "queued"));
    let q = Quark::new(&fake);
    let args = [
        "job",
        "submit",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
        "--idempotency-key",
        "nightly-2026-01-05",
    ];
    assert_eq!(q.run(&args).code, 0);
    assert_eq!(
        fake.requests("POST", "/jobs")[0].header("idempotency-key"),
        Some("nightly-2026-01-05")
    );
    let bad = q.run(&[
        "job",
        "submit",
        "--name",
        "t",
        "--image",
        "i",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
        "--idempotency-key",
        "",
    ]);
    assert_eq!(bad.code, exit::USAGE);
}

#[test]
fn retries_give_up_after_the_limit() {
    let fake = Fake::start();
    fake.on(
        "GET",
        "/queue",
        vec![Reply::error(503, "unavailable", "Down for maintenance.")],
    );
    let mut q = Quark::new(&fake);
    q.set("QUARK_RETRIES", "2");
    let r = q.run(&["queue"]);
    assert_eq!(r.code, exit::UNAVAILABLE);
    assert_eq!(r.error()["code"], "unavailable");
    assert_eq!(fake.requests("GET", "/queue").len(), 3);
}

#[test]
fn a_write_without_an_answer_is_outcome_unknown() {
    let fake = Fake::start();
    fake.on(
        "POST",
        "/jobs",
        vec![Reply::ok(job(JOB, "train", "queued")).delay(Duration::from_secs(3))],
    );
    let mut q = Quark::new(&fake);
    q.set("QUARK_REQUEST_TIMEOUT", "1")
        .set("QUARK_RETRIES", "1");
    let r = q.run(&[
        "job",
        "submit",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
    ]);
    assert_eq!(r.code, exit::UNAVAILABLE, "{}", r.stderr);
    let e = r.error();
    assert_eq!(e["code"], "outcome_unknown", "{e}");
    assert!(e["hint"].as_str().unwrap().contains("idempotency"), "{e}");
    let keys: Vec<String> = fake
        .requests("POST", "/jobs")
        .iter()
        .map(|s| s.header("idempotency-key").unwrap().to_string())
        .collect();
    assert_eq!(keys.len(), 2, "the keyed write is retried once");
    assert_eq!(keys[0], keys[1]);
}

#[test]
fn dry_run_estimates_and_exits_by_verdict() {
    let fake = Fake::start();
    let q = Quark::new(&fake);
    let args = [
        "job",
        "submit",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "4",
        "--memory",
        "16Gi",
        "--dry-run",
    ];

    fake.ok("POST", "/jobs", estimate(true, vec![]));
    let ok = q.run(&args);
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert_eq!(ok.json()["rate"], 8.0);
    let seen = fake.requests("POST", "/jobs");
    assert_eq!(seen[0].param("dry_run").as_deref(), Some("true"));
    assert_eq!(
        seen[0].header("idempotency-key"),
        None,
        "a dry run creates nothing"
    );

    fake.ok("POST", "/jobs", estimate(false, vec![]));
    let never = q.run(&args);
    assert_eq!(never.code, exit::USAGE);
    assert_eq!(never.error()["code"], "unschedulable");
    assert_eq!(
        never.json()["schedulable"],
        false,
        "the estimate is still printed"
    );

    fake.ok("POST", "/jobs", estimate(false, vec![json!({"field": "resources.gpu", "code": "unschedulable", "message": "No node has GPUs to hand out."})]));
    let no_gpu = q.run(&args);
    assert_eq!(no_gpu.code, exit::USAGE);
    assert!(
        no_gpu.error()["hint"]
            .as_str()
            .unwrap()
            .contains("quark node list"),
        "asking for less would not help"
    );

    fake.ok("POST", "/jobs", estimate(true, vec![json!({"field": "priority", "code": "max_priority", "message": "Your highest priority is high."})]));
    let denied = q.run(&args);
    assert_eq!(denied.code, exit::FORBIDDEN);
    let e = denied.error();
    assert_eq!(e["code"], "policy_denied");
    assert_eq!(e["violations"][0]["field"], "priority");
}

#[test]
fn estimate_compare_sends_one_estimate_per_shape() {
    let fake = Fake::start();
    fake.ok("POST", "/estimate", estimate(true, vec![]));
    let r = Quark::new(&fake).run(&[
        "estimate",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "4",
        "--memory",
        "16Gi",
        "--max-runtime",
        "2h",
        "--compare",
        "workers=2",
        "--compare",
        "cpu=8,memory=32Gi",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = fake.requests("POST", "/estimate");
    assert_eq!(seen.len(), 3, "the base shape and two others");
    let mut shapes: Vec<(Value, Value, Value)> = seen
        .iter()
        .map(|s| {
            let v = s.json();
            (
                v["resources"]["cpu"].clone(),
                v["resources"]["memory"].clone(),
                v["workers"].clone(),
            )
        })
        .collect();
    shapes.sort_by_key(|s| s.0.to_string() + &s.2.to_string());
    assert!(
        shapes.iter().any(|s| s.0 == "8" && s.1 == "32Gi"),
        "{shapes:?}"
    );
    assert!(shapes.iter().any(|s| s.2 == 2), "{shapes:?}");
    let out = r.json();
    assert_eq!(
        out.as_array()
            .map(Vec::len)
            .or_else(|| out["items"].as_array().map(Vec::len)),
        Some(3),
        "{out}"
    );

    let bad = Quark::new(&fake).run(&[
        "estimate",
        "--name",
        "t",
        "--image",
        "i",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
        "--compare",
        "colour=blue",
    ]);
    assert_eq!(bad.code, exit::USAGE, "{}", bad.stderr);
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

#[test]
fn every_error_code_has_its_exit_code() {
    let fake = Fake::start();
    let mut q = Quark::new(&fake);
    q.set("QUARK_RETRIES", "0");
    for code in ErrorCode::ALL {
        fake.on(
            "GET",
            "/queue",
            vec![
                Reply::error(code.http_status(), code.as_str(), "It went wrong.")
                    .header("x-request-id", "req-1"),
            ],
        );
        let r = q.run(&["queue"]);
        assert_eq!(r.code, code.exit_code(), "{}: {}", code.as_str(), r.stderr);
        let e = r.error();
        assert_eq!(e["code"], code.as_str());
        assert_eq!(e["message"], "It went wrong.");
        assert_eq!(e["request_id"], "req-1");
        assert!(r.stdout.is_empty(), "nothing on stdout when it failed");
    }
}

#[test]
fn errors_for_people_are_sentences() {
    let fake = Fake::start();
    fake.on("GET", "/queue", vec![Reply::json(403, json!({"error": {"code": "forbidden", "message": "Admins only.", "hint": "Ask an admin.", "retryable": false}}))]);
    let r = Quark::new(&fake).run(&["queue", "-o", "table"]);
    assert_eq!(r.code, exit::FORBIDDEN);
    assert!(
        r.stderr.contains("Admins only.") && r.stderr.contains("Ask an admin."),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains("{\"error\""), "{}", r.stderr);
}

#[test]
fn a_server_that_is_not_quark_is_explained() {
    let fake = Fake::start();
    fake.on(
        "GET",
        "/queue",
        vec![Reply::text(502, "<html>Bad Gateway</html>")],
    );
    let mut q = Quark::new(&fake);
    q.set("QUARK_RETRIES", "0");
    let r = q.run(&["queue"]);
    assert_eq!(r.code, exit::UNAVAILABLE);
    assert_eq!(r.error()["code"], "unavailable");
    assert!(r.error()["message"].as_str().unwrap().contains("502"));

    let none = Quark::bare().run(&["queue"]);
    assert_eq!(none.code, exit::UNAUTHENTICATED);
    assert!(
        none.error()["hint"]
            .as_str()
            .unwrap()
            .contains("quark auth login")
    );

    let mut down = Quark::bare();
    down.set("QUARK_SERVER", "http://127.0.0.1:9")
        .set("QUARK_TOKEN", "x")
        .set("QUARK_RETRIES", "0");
    let r = down.run(&["queue"]);
    assert_eq!(r.code, exit::UNAVAILABLE);
    assert!(r.error()["retryable"].as_bool().unwrap());
}

#[test]
fn usage_errors_are_json_for_programs() {
    let r = Quark::bare().run(&["job", "submit", "--cpu"]);
    assert_eq!(r.code, exit::USAGE);
    let e = r.error();
    assert_eq!(e["code"], "invalid_request");
    assert!(e["hint"].as_str().unwrap().contains("--help"), "{e}");

    let r = Quark::bare().run(&["jbo", "list"]);
    assert_eq!(r.code, exit::USAGE);

    let help = Quark::bare().run(&["job", "submit", "--help"]);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("Examples:"));
    let version = Quark::bare().run(&["--version"]);
    assert_eq!(version.code, 0);
    assert!(version.stdout.contains(env!("CARGO_PKG_VERSION")));
}

// ---------------------------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------------------------

#[test]
fn a_name_resolves_to_its_one_job() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(vec![job(JOB, "train", "running")], None),
    );
    fake.ok("GET", &format!("/jobs/{JOB}"), job(JOB, "train", "running"));
    let r = Quark::new(&fake).run(&["job", "get", "train"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        fake.requests("GET", "/jobs")[0].param("name").as_deref(),
        Some("train")
    );
    assert_eq!(r.json()["id"], JOB);
}

#[test]
fn a_shared_name_is_refused_with_the_ids() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(
            vec![job(JOB, "train", "running"), job(OTHER, "train", "failed")],
            None,
        ),
    );
    let r = Quark::new(&fake).run(&["job", "cancel", "train", "--yes"]);
    assert_eq!(r.code, exit::USAGE);
    let e = r.error();
    let v = e["violations"].as_array().unwrap();
    assert_eq!(v.len(), 2);
    assert!(v.iter().all(|x| x["code"] == "ambiguous_name"));
    assert!(e.to_string().contains(JOB) && e.to_string().contains(OTHER));
    assert!(
        fake.requests("POST", &format!("/jobs/{JOB}/cancel"))
            .is_empty(),
        "nothing was cancelled"
    );
}

#[test]
fn a_stage_s_name_is_its_newest_job_in_the_pipeline() {
    // The pipeline view decides, even when the jobs list has tied timestamps.
    let stage = |id: &str, pipeline: &str, at: &str| {
        let mut j = job(id, "train", "succeeded");
        j["spec"]["pipeline"] = json!(pipeline);
        j["submitted_at"] = json!(at);
        j
    };
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(
            vec![
                stage(OTHER, "moons", "2026-01-05T10:00:00Z"),
                stage(JOB, "moons", "2026-01-05T10:00:00Z"),
            ],
            None,
        ),
    );
    fake.ok(
        "GET",
        "/pipelines/moons",
        json!({"jobs":[job(JOB,"train","running")]}),
    );
    fake.ok("GET", &format!("/jobs/{JOB}"), job(JOB, "train", "running"));
    let r = Quark::new(&fake).run(&["job", "get", "train"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["id"], JOB);

    let r = Quark::new(&fake).run(&[
        "job",
        "wait",
        "moons/train",
        "--until",
        "running",
        "--timeout",
        "1s",
    ]);
    assert_eq!(r.json()["id"], JOB);
    // Two pipelines with a stage of the same name are two different jobs: still a question.
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(
            vec![
                stage(OTHER, "moons", "2026-01-05T09:00:00Z"),
                stage(JOB, "stars", "2026-01-05T10:00:00Z"),
            ],
            None,
        ),
    );
    let r = Quark::new(&fake).run(&["job", "get", "train"]);
    assert_eq!(r.code, exit::USAGE);
    assert_eq!(r.error()["violations"].as_array().unwrap().len(), 2);
    for reference in ["moons/train", "stars/train", JOB, OTHER] {
        assert!(r.error()["hint"].as_str().unwrap().contains(reference));
    }
}

#[test]
fn an_unknown_name_is_not_found() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(vec![job(JOB, "training", "running")], None),
    );
    let r = Quark::new(&fake).run(&["job", "get", "train"]);
    assert_eq!(r.code, exit::NOT_FOUND);
    assert_eq!(r.error()["code"], "not_found");
}

// ---------------------------------------------------------------------------------------------
// Confirmations, secrets
// ---------------------------------------------------------------------------------------------

#[test]
fn destructive_commands_need_yes_without_a_terminal() {
    let fake = Fake::start();
    fake.ok(
        "POST",
        &format!("/jobs/{JOB}/cancel"),
        job(JOB, "train", "cancelled"),
    );
    let q = Quark::new(&fake);
    let r = q.run(&["job", "cancel", JOB]);
    assert_eq!(r.code, exit::USAGE);
    assert!(r.error()["message"].as_str().unwrap().contains("--yes"));
    assert!(fake.seen().is_empty());
    let r = q.run(&["job", "cancel", JOB, "-y"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        fake.requests("POST", &format!("/jobs/{JOB}/cancel")).len(),
        1
    );
}

#[test]
fn secrets_come_from_stdin_files_or_the_environment() {
    let fake = Fake::start();
    fake.ok(
        "PUT",
        "/secrets/hf-token",
        json!({"name": "hf-token", "size_bytes": 6, "updated_at": "2026-01-05T09:00:00Z"}),
    );
    let mut q = Quark::new(&fake);

    let r = q.run_with_stdin(&["secret", "set", "hf-token"], "s3cr3t\n");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = fake.requests("PUT", "/secrets/hf-token");
    assert_eq!(
        seen[0].json(),
        json!({"value": "s3cr3t"}),
        "one trailing newline is dropped"
    );

    let r = q.run_with_stdin(&["secret", "set", "hf-token", "--keep-newline"], "line\n");
    assert_eq!(r.code, 0);
    assert_eq!(
        fake.requests("PUT", "/secrets/hf-token")[1].json()["value"],
        "line\n"
    );

    let file = support::write(q.home.path(), "key.pem", "-----BEGIN KEY-----\n");
    assert_eq!(
        q.run(&[
            "secret",
            "set",
            "hf-token",
            "--from-file",
            file.to_str().unwrap()
        ])
        .code,
        0
    );
    assert_eq!(
        fake.requests("PUT", "/secrets/hf-token")[2].json()["value"],
        "-----BEGIN KEY-----"
    );

    q.set("MY_TOKEN", "from-env");
    assert_eq!(
        q.run(&["secret", "set", "hf-token", "--from-env", "MY_TOKEN"])
            .code,
        0
    );
    assert_eq!(
        fake.requests("PUT", "/secrets/hf-token")[3].json()["value"],
        "from-env"
    );

    let empty = q.run_with_stdin(&["secret", "set", "hf-token"], "");
    assert_eq!(empty.code, exit::USAGE);
    let missing = q.run(&["secret", "set", "hf-token", "--from-env", "NOT_SET"]);
    assert_eq!(missing.code, exit::USAGE);
    let bad_name = q.run_with_stdin(&["secret", "set", "Not A Name"], "x");
    assert_eq!(bad_name.code, exit::USAGE);
    assert_eq!(fake.requests("PUT", "/secrets/hf-token").len(), 4);

    // There is no flag that takes a value on the command line.
    let r = q.run(&["secret", "set", "hf-token", "--value", "oops"]);
    assert_eq!(r.code, exit::USAGE);
}

#[test]
fn email_settings_take_secrets_from_files_variables_or_stdin() {
    let fake = Fake::start();
    let saved = json!({
        "source": "settings", "provider": "ses", "from": "Quark <noreply@example.com>",
        "via": "Amazon SES (eu-west-1)",
        "ses": {"region": "eu-west-1", "access_key_id": "AKIAIOSFODNN7EXAMPLE", "port": 465},
        "has_secret": true, "updated_by": "ada", "updated_at": "2026-01-05T09:00:00Z",
    });
    fake.on("PUT", "/settings/mail", vec![Reply::ok(saved.clone()); 4]);
    fake.ok("GET", "/settings/mail", saved);
    let mut q = Quark::new(&fake);
    let ses = [
        "settings",
        "email",
        "set",
        "ses",
        "--from",
        "Quark <noreply@example.com>",
        "--region",
        "eu-west-1",
        "--access-key-id",
        "AKIAIOSFODNN7EXAMPLE",
    ];
    let file = support::write(
        q.home.path(),
        "ses.key",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n",
    );
    let mut args = ses.to_vec();
    args.extend(["--secret-file", file.to_str().unwrap()]);
    let r = q.run(&args);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("Amazon SES (eu-west-1)"), "{}", r.stdout);
    assert!(r.json()["has_secret"].as_bool().unwrap());
    assert!(!r.stdout.contains("EXAMPLEKEY"));
    let sent = fake.requests("PUT", "/settings/mail");
    assert_eq!(
        sent[0].json(),
        json!({"provider": "ses", "from": "Quark <noreply@example.com>", "region": "eu-west-1",
               "access_key_id": "AKIAIOSFODNN7EXAMPLE", "port": 465,
               "secret_access_key": "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"})
    );
    // No secret given: the saved one is kept.
    assert_eq!(q.run(&ses).code, 0);
    assert!(
        fake.requests("PUT", "/settings/mail")[1]
            .json()
            .get("secret_access_key")
            .is_none()
    );

    let smtp = [
        "settings",
        "email",
        "set",
        "smtp",
        "--from",
        "noreply@example.com",
        "--host",
        "smtp.example.com",
        "--username",
        "quark",
        "--password-stdin",
    ];
    assert_eq!(q.run_with_stdin(&smtp, "hunter22\n").code, 0);
    assert_eq!(
        fake.requests("PUT", "/settings/mail")[2].json(),
        json!({"provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com",
               "port": 587, "security": "starttls", "username": "quark", "password": "hunter22"})
    );
    q.set("SMTP_PW", "from-env");
    let mut args = smtp[..smtp.len() - 1].to_vec();
    args.extend(["--security", "tls", "--password-env", "SMTP_PW"]);
    assert_eq!(q.run(&args).code, 0);
    let last = &fake.requests("PUT", "/settings/mail")[3].json();
    assert_eq!(
        (last["port"].clone(), last["password"].clone()),
        (json!(465), json!("from-env"))
    );

    assert_eq!(
        q.run_with_stdin(&smtp, "").code,
        exit::USAGE,
        "an empty secret is refused"
    );
    let mut args = ses.to_vec();
    args.extend(["--secret-access-key", "oops"]);
    assert_eq!(
        q.run(&args).code,
        exit::USAGE,
        "no flag takes a secret on the command line"
    );
    assert_eq!(fake.requests("PUT", "/settings/mail").len(), 4);

    let r = q.run(&["settings", "email", "-o", "table"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("access key id"), "{}", r.stdout);
}

#[test]
fn a_failed_test_email_is_not_sent_again() {
    let fake = Fake::start();
    fake.on(
        "POST",
        "/settings/mail/test",
        vec![
            Reply::error(503, "unavailable", "535 Authentication Credentials Invalid"),
            Reply::ok(json!({"to": "ada@example.com", "via": "Amazon SES (eu-west-1)"})),
        ],
    );
    let q = Quark::new(&fake);
    let r = q.run(&["settings", "email", "test"]);
    assert_eq!(r.code, exit::UNAVAILABLE);
    assert!(
        r.stderr.contains("535 Authentication Credentials Invalid"),
        "{}",
        r.stderr
    );
    assert_eq!(fake.requests("POST", "/settings/mail/test").len(), 1);
    let r = q.run(&["settings", "email", "test", "-o", "table"]);
    assert_eq!(r.code, 0);
    assert_eq!(
        r.stdout,
        "Sent a test email to ada@example.com through Amazon SES (eu-west-1).\n"
    );

    fake.on("DELETE", "/settings/mail", vec![Reply::empty(204)]);
    assert_eq!(q.run(&["settings", "email", "off", "--yes"]).code, 0);
}

#[test]
fn invites_say_whether_they_were_emailed() {
    let fake = Fake::start();
    let created = |email: Value| {
        json!({"user": support::user("grace"), "invite_url": "https://quark.example.com/invite/abc",
               "invite_email": email})
    };
    fake.on(
        "POST",
        "/users",
        vec![
            Reply::ok(created(json!({"status": "sent", "to": "grace@example.com"}))),
            Reply::ok(created(json!({"status": "failed", "to": "grace@example.com", "error": "554 Message rejected"}))),
            Reply::ok(created(json!({"status": "skipped"}))),
        ],
    );
    let q = Quark::new(&fake);
    let create = [
        "user",
        "create",
        "grace",
        "--email",
        "grace@example.com",
        "-o",
        "table",
    ];
    let r = q.run(&create);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("Email: sent to grace@example.com"),
        "{}",
        r.stdout
    );
    let r = q.run(&create);
    assert!(
        r.stdout
            .contains("Email: failed to grace@example.com: 554 Message rejected"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("/invite/abc"), "the link is still shown");
    let mut no = create.to_vec();
    no.push("--no-email");
    let r = q.run(&no);
    assert!(r.stdout.contains("not sent (--no-email)"), "{}", r.stdout);
    let bodies = fake.requests("POST", "/users");
    assert_eq!(bodies[0].json()["send_email"], true);
    assert_eq!(bodies[2].json()["send_email"], false);

    fake.on(
        "POST",
        "/users/grace/invite",
        vec![Reply::ok(json!({
            "id": "inv-4kz7n2qf8m", "username": "grace", "created_by": "ada", "url": "https://quark.example.com/reset/abc", "kind": "reset",
            "expires_at": "2026-01-12T09:00:00Z", "created_at": "2026-01-05T09:00:00Z",
            "email": {"status": "off"},
        })); 2],
    );
    let r = q.run(&["user", "invite", "grace", "--no-email", "-o", "table"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("this server does not send email"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("a new password"), "{}", r.stdout);
    assert_eq!(
        fake.requests("POST", "/users/grace/invite")[0]
            .param("send_email")
            .as_deref(),
        Some("false")
    );
    let r = q.run(&["user", "invite", "grace", "--json"]);
    assert_eq!(r.json()["email"]["status"], "off");
    assert_eq!(
        fake.requests("POST", "/users/grace/invite")[1].param("send_email"),
        None
    );
}

// ---------------------------------------------------------------------------------------------
// Waiting and logs
// ---------------------------------------------------------------------------------------------

#[test]
fn wait_ends_with_the_job() {
    let fake = Fake::start();
    let q = Quark::new(&fake);
    let path = format!("/jobs/{JOB}");

    fake.on(
        "GET",
        &path,
        vec![
            Reply::ok(job(JOB, "train", "queued")),
            Reply::ok(job(JOB, "train", "running")),
            Reply::ok(job(JOB, "train", "succeeded")),
        ],
    );
    let r = q.run(&["job", "wait", JOB, "--interval", "1s"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["state"], "succeeded");
    assert!(
        r.stderr.contains("running"),
        "state changes are reported on stderr: {}",
        r.stderr
    );

    fake.on(
        "GET",
        &path,
        vec![
            Reply::ok(job(JOB, "train", "queued")),
            Reply::ok(job(JOB, "train", "running")),
        ],
    );
    let r = q.run(&["job", "wait", JOB, "--until", "running", "--interval", "1s"]);
    assert_eq!(r.code, 0, "{}", r.stderr);

    fake.on("GET", &path, vec![Reply::ok(job(JOB, "train", "failed"))]);
    let r = q.run(&["job", "wait", JOB]);
    assert_eq!(r.code, exit::FAILED);
    assert_eq!(
        r.json()["state"],
        "failed",
        "the job is printed whatever happened"
    );
    assert_eq!(r.error()["code"], "workload_failed");
    assert!(
        r.error()["hint"].as_str().unwrap().contains("logs"),
        "{}",
        r.stderr
    );
}

#[test]
fn wait_times_out_without_cancelling() {
    let fake = Fake::start();
    let path = format!("/jobs/{JOB}");
    fake.on("GET", &path, vec![Reply::ok(job(JOB, "train", "running"))]);
    let start = Instant::now();
    let r = Quark::new(&fake).run(&["job", "wait", JOB, "--timeout", "2s", "--interval", "1s"]);
    assert_eq!(r.code, exit::TIMEOUT, "{}", r.stderr);
    assert!(start.elapsed() < Duration::from_secs(6));
    assert_eq!(r.error()["code"], "timeout");
    assert_eq!(r.json()["state"], "running", "the last state is printed");
    assert!(
        fake.seen().iter().all(|s| s.method == "GET"),
        "a timeout changes nothing"
    );
}

#[test]
fn wait_rides_out_a_flaky_server() {
    let fake = Fake::start();
    fake.on(
        "GET",
        &format!("/jobs/{JOB}"),
        vec![
            Reply::error(503, "unavailable", "Restarting."),
            Reply::ok(job(JOB, "train", "succeeded")),
        ],
    );
    let mut q = Quark::new(&fake);
    q.set("QUARK_RETRIES", "0");
    let r = q.run(&["job", "wait", JOB, "--interval", "1s"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[test]
fn logs_are_text_even_with_json() {
    let fake = Fake::start();
    fake.on(
        "GET",
        &format!("/jobs/{JOB}/logs"),
        vec![Reply::text(200, "epoch 1\nepoch 2\n")],
    );
    let r = Quark::new(&fake).run(&["job", "logs", JOB, "--tail", "2", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "epoch 1\nepoch 2\n");
    let seen = &fake.requests("GET", &format!("/jobs/{JOB}/logs"))[0];
    assert_eq!(seen.param("tail").as_deref(), Some("2"));
}

#[test]
fn followed_logs_stream_as_they_come() {
    let fake = Fake::start();
    fake.on(
        "GET",
        &format!("/jobs/{JOB}/logs"),
        vec![Reply::stream(
            200,
            vec![
                (Duration::ZERO, "one\n"),
                (Duration::from_millis(300), "two\n"),
            ],
        )],
    );
    fake.ok(
        "GET",
        &format!("/jobs/{JOB}"),
        job(JOB, "train", "succeeded"),
    );
    let r = Quark::new(&fake).run(&["job", "logs", JOB, "--follow"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.starts_with("one\ntwo\n"), "{}", r.stdout);
    assert_eq!(
        fake.requests("GET", &format!("/jobs/{JOB}/logs"))[0]
            .param("follow")
            .as_deref(),
        Some("true")
    );
}

/// The server names its topics in the plural. A filter written either way hears them, and is
/// always told when changes were missed.
#[test]
fn events_are_filtered_by_the_topics_the_server_sends() {
    let stream = || {
        Reply::stream(
            200,
            vec![
                (Duration::ZERO, "data: {\"topic\":\"queue\"}\n\n"),
                (
                    Duration::ZERO,
                    "data: {\"topic\":\"jobs\",\"id\":\"j-4kz7n2qf8m\",\"owner\":\"ada\"}\n\n",
                ),
                (Duration::ZERO, "data: {\"topic\":\"resync\"}\n\n"),
                (Duration::ZERO, "data: {\"topic\":\"services\"}\n\n"),
            ],
        )
    };
    for asked in ["jobs", "job"] {
        let fake = Fake::start();
        fake.on("GET", "/events", vec![stream()]);
        let r = Quark::new(&fake).run(&["events", "--topic", asked, "--count", "2"]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        let topics: Vec<Value> = r
            .stdout
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["topic"].clone())
            .collect();
        assert_eq!(topics, vec![json!("jobs"), json!("resync")], "{}", r.stdout);
    }
    let fake = Fake::start();
    let r = Quark::new(&fake).run(&["events", "--topic", "usage"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("is not a topic"), "{}", r.stderr);
}

/// `quark job logs -f | head -1`: once the reader has its line and leaves, the command stops.
/// It used to take a closed stdout for the end of the stream, see that the job still ran, and
/// reconnect every two seconds for as long as the job lived.
#[test]
fn following_logs_stops_when_nobody_reads_them() {
    use std::io::{BufRead, BufReader};

    let fake = Fake::start();
    let lines: Vec<(Duration, &str)> = std::iter::once((Duration::ZERO, "one\n"))
        .chain(std::iter::repeat_n(
            (Duration::from_millis(150), "more\n"),
            80,
        ))
        .collect();
    fake.on(
        "GET",
        &format!("/jobs/{JOB}/logs"),
        vec![Reply::stream(200, lines)],
    );
    fake.ok("GET", &format!("/jobs/{JOB}"), job(JOB, "train", "running"));
    let mut child = Quark::new(&fake).spawn(&["job", "logs", JOB, "--follow"]);
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    stdout.read_line(&mut first).unwrap();
    assert_eq!(first, "one\n");
    // The reader leaves, as `head` does.
    drop(stdout);

    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the command kept following logs nobody reads");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(0));
    assert_eq!(fake.requests("GET", &format!("/jobs/{JOB}/logs")).len(), 1);
}

/// A job that takes a second can be over before its log was ever followed: the followed stream
/// closes with nothing in it. The log is kept, so it is read once before the outcome is printed.
#[test]
fn a_job_over_before_it_was_followed_still_shows_its_log() {
    let fake = Fake::start();
    fake.on(
        "GET",
        &format!("/jobs/{JOB}/logs"),
        vec![Reply::text(200, ""), Reply::text(200, "one\ntwo\n")],
    );
    fake.ok(
        "GET",
        &format!("/jobs/{JOB}"),
        job(JOB, "train", "succeeded"),
    );
    let r = Quark::new(&fake).run(&["job", "logs", JOB, "--follow", "--tail", "50"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.starts_with("one\ntwo\n"), "{}", r.stdout);
    let asked = fake.requests("GET", &format!("/jobs/{JOB}/logs"));
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].param("follow").as_deref(), Some("true"));
    assert_eq!(asked[1].param("follow"), None);
    assert_eq!(asked[1].param("tail").as_deref(), Some("50"));

    // With its lines already printed, nothing is read a second time.
    let fake = Fake::start();
    fake.on(
        "GET",
        &format!("/jobs/{JOB}/logs"),
        vec![Reply::text(200, "one\ntwo\n")],
    );
    fake.ok("GET", &format!("/jobs/{JOB}"), job(JOB, "train", "failed"));
    let r = Quark::new(&fake).run(&["job", "logs", JOB, "--follow"]);
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(r.stdout.starts_with("one\ntwo\n"), "{}", r.stdout);
    assert_eq!(r.stdout.matches("one\n").count(), 1, "{}", r.stdout);
    assert_eq!(fake.requests("GET", &format!("/jobs/{JOB}/logs")).len(), 1);
}

/// Coming back after a stream closed early asks for new lines only, so nothing is printed
/// twice. With nothing printed yet there is nothing to repeat, and asking for new lines only
/// would skip whatever the job wrote in between: the first question is asked again.
#[test]
fn coming_back_to_a_log_asks_for_new_lines_only_once_some_were_printed() {
    let logs = format!("/jobs/{JOB}/logs");
    let quiet = Fake::start();
    quiet.on(
        "GET",
        &logs,
        vec![Reply::text(200, ""), Reply::text(200, "one\n")],
    );
    quiet.on(
        "GET",
        &format!("/jobs/{JOB}"),
        vec![
            Reply::ok(job(JOB, "train", "running")),
            Reply::ok(job(JOB, "train", "succeeded")),
        ],
    );
    let printed = Fake::start();
    printed.on(
        "GET",
        &logs,
        vec![Reply::text(200, "one\n"), Reply::text(200, "two\n")],
    );
    printed.on(
        "GET",
        &format!("/jobs/{JOB}"),
        vec![
            Reply::ok(job(JOB, "train", "running")),
            Reply::ok(job(JOB, "train", "succeeded")),
        ],
    );
    let args = ["job", "logs", JOB, "--follow", "--tail", "5"];
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| Quark::new(&quiet).run(&args));
        let b = s.spawn(|| Quark::new(&printed).run(&args));
        (a.join().unwrap(), b.join().unwrap())
    });

    assert_eq!(a.code, 0, "{}", a.stderr);
    assert!(a.stdout.starts_with("one\n"), "{}", a.stdout);
    let asked = quiet.requests("GET", &logs);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].param("tail").as_deref(), Some("5"));
    assert_eq!(asked[1].param("follow").as_deref(), Some("true"));

    assert_eq!(b.code, 0, "{}", b.stderr);
    assert!(b.stdout.starts_with("one\ntwo\n"), "{}", b.stdout);
    let asked = printed.requests("GET", &logs);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].param("tail").as_deref(), Some("0"));
}

/// `--attempt 1 --follow` on a job that has gone on to its second attempt prints the first and
/// stops. It used to come back every two seconds until the whole job ended.
#[test]
fn following_a_named_attempt_ends_with_that_attempt() {
    let fake = Fake::start();
    fake.on(
        "GET",
        &format!("/jobs/{JOB}/logs"),
        vec![Reply::text(200, "try 1\n")],
    );
    let mut again = job(JOB, "train", "running");
    again["attempt"] = json!(2);
    fake.ok("GET", &format!("/jobs/{JOB}"), again);
    let r = Quark::new(&fake).run(&["job", "logs", JOB, "--follow", "--attempt", "1"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "try 1\n");
    let asked = fake.requests("GET", &format!("/jobs/{JOB}/logs"));
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].param("attempt").as_deref(), Some("1"));
}

// ---------------------------------------------------------------------------------------------
// Profiles, sign-in
// ---------------------------------------------------------------------------------------------

/// The configuration file as it is on disk. Its keys are the ones it had when a profile was
/// called a context (`current`, `contexts`), so an older command can still read it.
fn config(q: &Quark) -> Value {
    serde_json::from_slice(&std::fs::read(q.config_dir().join("config.json")).unwrap()).unwrap()
}

/// The name a first sign-in to a fake server gives its profile: the server's host.
const LOCAL: &str = "127.0.0.1";

/// Signs in to a fake with a token on stdin, as a person with no profile flags would.
fn sign_in(q: &Quark, server: &str, token: &str, extra: &[&str]) -> Run {
    let mut args = vec!["auth", "login", "--server", server, "--token-stdin"];
    args.extend_from_slice(extra);
    q.run_with_stdin(&args, token)
}

#[test]
fn login_with_a_token_from_stdin_saves_a_private_profile() {
    let fake = Fake::start();
    fake.ok("GET", "/auth/me", me("ada", &["read", "write", "registry"]));
    fake.ok("GET", "/queue", json!([]));
    let q = Quark::bare();
    let r = q.run_with_stdin(
        &[
            "auth",
            "login",
            "--server",
            &format!("{}/", fake.url()),
            "--token-stdin",
        ],
        "qk_from_stdin\n",
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["user"]["username"], "ada");
    assert_eq!(
        fake.requests("GET", "/auth/me")[0].header("authorization"),
        Some("Bearer qk_from_stdin")
    );

    assert_eq!(
        r.stderr.trim_end(),
        format!(
            "Signed in as ada on {} (new profile {LOCAL}, now current).",
            fake.url()
        ),
        "one line says where the sign-in went"
    );

    let c = config(&q);
    assert_eq!(c["current"], LOCAL, "named after the server's host");
    assert_eq!(
        c["contexts"][LOCAL]["server"],
        fake.url(),
        "the trailing slash is dropped"
    );
    assert_eq!(c["contexts"][LOCAL]["token"], "qk_from_stdin");
    assert_eq!(c["contexts"][LOCAL]["username"], "ada");
    assert_eq!(c["contexts"][LOCAL]["token_id"], "t-4kz7n2qf8m");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(q.config_dir().join("config.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Later commands use the profile.
    assert_eq!(q.run(&["queue"]).code, 0);
    assert_eq!(
        fake.requests("GET", "/queue")[0].header("authorization"),
        Some("Bearer qk_from_stdin")
    );
    let token = q.run(&["auth", "token"]);
    assert_eq!(token.stdout, "qk_from_stdin\n");

    // A refused token is not saved.
    let fake2 = Fake::start();
    fake2.on(
        "GET",
        "/auth/me",
        vec![Reply::error(401, "unauthenticated", "Unknown token.")],
    );
    let r = q.run_with_stdin(
        &[
            "auth",
            "login",
            "--server",
            &fake2.url(),
            "--profile",
            "other",
            "--token-stdin",
        ],
        "qk_bad",
    );
    assert_eq!(r.code, exit::UNAUTHENTICATED);
    let c = config(&q);
    assert!(c["contexts"].get("other").is_none());
    assert_eq!(c["contexts"].as_object().unwrap().len(), 1);
    assert_eq!(c["current"], LOCAL);
}

#[test]
fn a_profiles_token_never_goes_to_another_server() {
    let home_fake = Fake::start();
    home_fake.ok("GET", "/auth/me", me("ada", &["read"]));
    let q = Quark::bare();
    assert_eq!(
        q.run_with_stdin(
            &[
                "auth",
                "login",
                "--server",
                &home_fake.url(),
                "--token-stdin"
            ],
            "qk_home"
        )
        .code,
        0
    );

    let elsewhere = Fake::start();
    elsewhere.ok("GET", "/queue", json!([]));
    let mut q2 = Quark::bare();
    q2.home = q.home; // the same configuration
    q2.set("QUARK_CONFIG_DIR", &q2.config_dir().to_string_lossy());
    q2.set("QUARK_SERVER", &elsewhere.url());
    let r = q2.run(&["queue"]);
    assert_eq!(r.code, exit::UNAUTHENTICATED, "{}", r.stderr);
    assert!(
        elsewhere.seen().is_empty(),
        "nothing was sent without a token"
    );

    q2.set("QUARK_TOKEN", "qk_env");
    assert_eq!(q2.run(&["queue"]).code, 0);
    assert_eq!(
        elsewhere.requests("GET", "/queue")[0].header("authorization"),
        Some("Bearer qk_env")
    );

    // Naming the profile changes nothing: its token still belongs to its own server only.
    q2.unset("QUARK_TOKEN");
    for selector in [
        &["queue", "--profile", LOCAL][..],
        &["queue", "--context", LOCAL][..],
    ] {
        let r = q2.run(selector);
        assert_eq!(r.code, exit::UNAUTHENTICATED, "{}", r.stderr);
    }
    q2.set("QUARK_PROFILE", LOCAL);
    assert_eq!(q2.run(&["queue"]).code, exit::UNAUTHENTICATED);
    assert_eq!(
        elsewhere.requests("GET", "/queue").len(),
        1,
        "only the request that carried QUARK_TOKEN was sent"
    );
    assert!(
        elsewhere
            .seen()
            .iter()
            .all(|r| r.header("authorization") != Some("Bearer qk_home")),
        "the profile's token never left for another server"
    );

    // The same address from the environment is the profile's own server, so the token goes.
    home_fake.ok("GET", "/queue", json!([]));
    q2.unset("QUARK_PROFILE");
    q2.set("QUARK_SERVER", &home_fake.url());
    assert_eq!(q2.run(&["queue"]).code, 0);
    assert_eq!(
        home_fake.requests("GET", "/queue")[0].header("authorization"),
        Some("Bearer qk_home")
    );
}

#[test]
fn profiles_can_be_added_used_and_removed() {
    let a = Fake::start();
    a.ok("GET", "/queue", json!(["a"]));
    let b = Fake::start();
    b.ok("GET", "/auth/me", me("grace", &["read"]));
    b.ok("GET", "/queue", json!(["b"]));
    let mut q = Quark::bare();
    q.set("QUARK_TOKEN", "qk_env_for_a");

    assert_eq!(
        q.run(&["profile", "add", "a", "--server", &a.url()]).code,
        0
    );
    q.unset("QUARK_TOKEN");
    assert_eq!(
        q.run_with_stdin(
            &["profile", "add", "b", "--server", &b.url(), "--token-stdin"],
            "qk_b"
        )
        .code,
        0
    );
    let list = q.run(&["profile", "list"]);
    let items = list.json()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(
        list.json()["current"],
        "a",
        "adding does not switch unless --use"
    );
    assert!(!list.stdout.contains("qk_b"), "tokens are never listed");

    assert_eq!(q.run(&["queue", "--profile", "b"]).json(), json!(["b"]));
    let used = q.run(&["profile", "use", "b"]);
    assert_eq!(used.code, 0);
    assert_eq!(
        used.json(),
        json!({"profile": "b", "context": "b", "current": "b"})
    );
    assert_eq!(q.run(&["queue"]).json(), json!(["b"]));
    q.set("QUARK_PROFILE", "b");
    assert_eq!(q.run(&["queue"]).json(), json!(["b"]));
    q.unset("QUARK_PROFILE");

    // A name that is no profile: the error says so, lists the ones there are and how to add it.
    for r in [
        q.run(&["profile", "use", "nope"]),
        q.run(&["queue", "--profile", "nope"]),
    ] {
        assert_eq!(r.code, exit::NOT_FOUND);
        let e = r.error();
        assert_eq!(e["message"], "There is no profile named \"nope\".");
        assert_eq!(
            e["hint"],
            "Known profiles: a, b. Add one with quark profile add nope --server <url>."
        );
    }
    assert_eq!(
        q.run(&["profile", "add", "bad", "--server", "not a url"])
            .code,
        exit::USAGE
    );
    for name in ["Bad", "-bad", "bad-", "has space", "a/b"] {
        let r = q.run(&["profile", "add", name, "--server", &a.url()]);
        assert_eq!(r.code, exit::USAGE, "{name}: {}", r.stderr);
    }
    // Changing a profile's server forgets its token: it belongs to the server that issued it.
    assert_eq!(
        q.run(&["profile", "add", "b", "--server", &a.url()]).code,
        0
    );
    let c = config(&q);
    assert_eq!(c["contexts"]["b"]["server"], a.url());
    assert!(c["contexts"]["b"].get("token").is_none());

    assert_eq!(q.run(&["profile", "remove", "a"]).code, 0);
    let c = config(&q);
    assert!(c["contexts"].get("a").is_none());
    assert_eq!(
        c["current"], "b",
        "removing another profile changes nothing"
    );
}

/// The profile a command uses: `--profile`, then `QUARK_PROFILE`, then `QUARK_CONTEXT` (its
/// older name), then the current profile.
#[test]
fn the_profile_is_chosen_by_flag_then_environment_then_the_current_one() {
    let fakes: Vec<(&str, Fake)> = ["flag", "env", "old-env", "saved"]
        .into_iter()
        .map(|name| {
            let fake = Fake::start();
            fake.ok("GET", "/queue", json!([name]));
            (name, fake)
        })
        .collect();
    let mut q = Quark::bare();
    // The profiles are added signed out; the token comes from the environment for all of them.
    q.set("QUARK_TOKEN", "qk_env");
    for (name, fake) in &fakes {
        let r = q.run(&["profile", "add", name, "--server", &fake.url()]);
        assert_eq!(r.code, 0, "{}", r.stderr);
    }
    assert_eq!(q.run(&["profile", "use", "saved"]).code, 0);
    let who = |q: &Quark, args: &[&str]| {
        let r = q.run(args);
        assert_eq!(r.code, 0, "{}", r.stderr);
        r.json()[0].as_str().unwrap().to_string()
    };

    assert_eq!(who(&q, &["queue"]), "saved");
    assert_eq!(q.run(&["profile", "current"]).stdout, "saved\n");

    q.set("QUARK_CONTEXT", "old-env");
    assert_eq!(
        who(&q, &["queue"]),
        "old-env",
        "the older variable still counts"
    );

    q.set("QUARK_PROFILE", "env");
    assert_eq!(
        who(&q, &["queue"]),
        "env",
        "QUARK_PROFILE wins over QUARK_CONTEXT"
    );
    let current = q.run(&["profile", "current"]);
    assert_eq!(current.stdout, "env\n");

    assert_eq!(who(&q, &["queue", "--profile", "flag"]), "flag");
    assert_eq!(who(&q, &["--profile", "flag", "queue"]), "flag");
    assert_eq!(
        q.run(&["profile", "current", "--profile", "flag"]).stdout,
        "flag\n"
    );

    // An empty variable is as good as unset.
    q.set("QUARK_PROFILE", "");
    assert_eq!(who(&q, &["queue"]), "old-env");
    q.set("QUARK_CONTEXT", "");
    assert_eq!(who(&q, &["queue"]), "saved");

    // A name from the environment that is no profile is an error, not a fall back to another
    // server.
    q.set("QUARK_PROFILE", "typo");
    let r = q.run(&["queue"]);
    assert_eq!(r.code, exit::NOT_FOUND);
    assert_eq!(r.error()["message"], "There is no profile named \"typo\".");
    assert!(
        fakes
            .iter()
            .all(|(_, f)| f.requests("GET", "/queue").len() <= 3)
    );
}

/// What a profile was called before 0.2 keeps working: the command, the flag, the variable, the
/// sign-in's `--name`, and the `context` field of the JSON.
#[test]
fn the_older_words_for_a_profile_still_work() {
    let a = Fake::start();
    a.ok("GET", "/queue", json!(["a"]));
    a.ok("GET", "/auth/me", me("ada", &["read"]));
    let b = Fake::start();
    b.ok("GET", "/queue", json!(["b"]));
    b.ok("GET", "/auth/me", me("grace", &["read"]));
    let mut q = Quark::bare();

    let added = q.run(&["context", "add", "a", "--server", &a.url()]);
    assert_eq!(added.code, 0, "{}", added.stderr);
    assert_eq!(added.json()["context"], "a");
    assert_eq!(added.json()["profile"], "a");
    // `--name` was how a sign-in named its context.
    let r = sign_in(&q, &b.url(), "qk_b", &["--name", "b", "--no-use"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(config(&q)["contexts"]["b"]["token"], "qk_b");

    let list = q.run(&["context", "list"]);
    assert_eq!(list.code, 0, "{}", list.stderr);
    assert_eq!(list.json()["current"], "a");
    assert_eq!(list.json()["items"].as_array().unwrap().len(), 2);
    assert_eq!(q.run(&["context", "ls"]).json(), list.json());

    assert_eq!(q.run(&["queue", "--context", "b"]).json(), json!(["b"]));
    assert_eq!(q.run(&["--context=b", "queue"]).json(), json!(["b"]));
    q.set("QUARK_CONTEXT", "b");
    assert_eq!(q.run(&["queue"]).json(), json!(["b"]));
    q.unset("QUARK_CONTEXT");

    assert_eq!(q.run(&["context", "use", "b"]).code, 0);
    assert_eq!(config(&q)["current"], "b");
    let status = q.run(&["auth", "status"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    assert_eq!(status.json()["context"], "b");
    assert_eq!(status.json()["profile"], "b");
    // What scripts compare the sources against has not changed either.
    assert_eq!(status.json()["server_source"], "context");
    assert_eq!(status.json()["token_source"], "context");

    assert_eq!(q.run(&["context", "remove", "b"]).code, 0);
    assert!(config(&q)["contexts"].get("b").is_none());

    // The old words are understood, not advertised.
    let help = q.run(&["--help"]);
    assert!(help.stdout.contains("--profile"), "{}", help.stdout);
    assert!(!help.stdout.contains("--context"), "{}", help.stdout);
    assert!(help.stdout.contains("\n  profile "), "{}", help.stdout);
    assert!(!help.stdout.contains("\n  context "), "{}", help.stdout);
    let login = q.run(&["auth", "login", "--help"]);
    assert!(!login.stdout.contains("--name"), "{}", login.stdout);
}

/// The reason profiles exist: signing in to a second server must leave the first one signed in.
#[test]
fn signing_in_to_a_second_server_makes_a_second_profile() {
    let first = Fake::start();
    first.ok("GET", "/auth/me", me("ada", &["read"]));
    first.ok("GET", "/queue", json!(["first"]));
    let second = Fake::start();
    second.ok("GET", "/auth/me", me("grace", &["read"]));
    second.ok("GET", "/queue", json!(["second"]));
    let third = Fake::start();
    third.ok("GET", "/auth/me", me("linus", &["read"]));
    let q = Quark::bare();

    assert_eq!(sign_in(&q, &first.url(), "qk_first", &[]).code, 0);
    let r = sign_in(&q, &second.url(), "qk_second", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let second_name = format!("{LOCAL}-2");
    assert_eq!(
        r.stderr.trim_end(),
        format!(
            "Signed in as grace on {} (new profile {second_name}, now current).",
            second.url()
        )
    );

    let c = config(&q);
    assert_eq!(c["contexts"].as_object().unwrap().len(), 2);
    assert_eq!(c["current"], second_name.as_str());
    assert_eq!(
        c["contexts"][LOCAL],
        json!({"server": first.url(), "token": "qk_first", "username": "ada", "token_id": "t-4kz7n2qf8m"}),
        "the first sign-in is untouched"
    );
    assert_eq!(c["contexts"][&second_name]["server"], second.url());
    assert_eq!(c["contexts"][&second_name]["token"], "qk_second");
    assert_eq!(c["contexts"][&second_name]["username"], "grace");

    // Both stay usable, each with its own token.
    assert_eq!(q.run(&["queue"]).json(), json!(["second"]));
    assert_eq!(
        q.run(&["queue", "--profile", LOCAL]).json(),
        json!(["first"])
    );
    assert_eq!(
        first.requests("GET", "/queue")[0].header("authorization"),
        Some("Bearer qk_first")
    );
    assert_eq!(
        second.requests("GET", "/queue")[0].header("authorization"),
        Some("Bearer qk_second")
    );

    // --no-use still makes the profile, and leaves the current one alone.
    let r = sign_in(&q, &third.url(), "qk_third", &["--no-use"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stderr.trim_end(),
        format!(
            "Signed in as linus on {} (new profile {LOCAL}-3; the current profile is still {second_name}).",
            third.url()
        )
    );
    let c = config(&q);
    assert_eq!(c["current"], second_name.as_str());
    assert_eq!(c["contexts"][format!("{LOCAL}-3")]["token"], "qk_third");

    // A host with a name gives the profile that name.
    let named = Fake::start();
    named.ok("GET", "/auth/me", me("ada", &["read"]));
    let by_name = named.url().replace(LOCAL, "localhost");
    let r = sign_in(&q, &by_name, "qk_named", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let c = config(&q);
    assert_eq!(c["current"], "localhost");
    assert_eq!(c["contexts"]["localhost"]["server"], by_name.as_str());
    assert_eq!(c["contexts"].as_object().unwrap().len(), 4);
}

#[test]
fn signing_in_again_to_a_known_server_reuses_its_profile() {
    let first = Fake::start();
    first.ok("GET", "/auth/me", me("ada", &["read"]));
    let second = Fake::start();
    second.ok("GET", "/auth/me", me("grace", &["read"]));
    let q = Quark::bare();
    assert_eq!(sign_in(&q, &first.url(), "qk_old", &[]).code, 0);
    assert_eq!(sign_in(&q, &second.url(), "qk_second", &[]).code, 0);
    let second_name = format!("{LOCAL}-2");
    assert_eq!(config(&q)["current"], second_name.as_str());

    // The first server again, while the other profile is current, and spelt with a slash.
    let r = sign_in(&q, &format!("{}/", first.url()), "qk_new", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stderr.trim_end(),
        format!(
            "Signed in as ada on {} (profile {LOCAL}, now current).",
            first.url()
        )
    );
    let c = config(&q);
    assert_eq!(
        c["contexts"].as_object().unwrap().len(),
        2,
        "no third profile"
    );
    assert_eq!(c["contexts"][LOCAL]["token"], "qk_new");
    assert_eq!(c["contexts"][&second_name]["token"], "qk_second");
    assert_eq!(c["current"], LOCAL);

    // With no --server, a sign-in is to the current profile's server.
    let r = q.run_with_stdin(&["auth", "login", "--token-stdin"], "qk_newer");
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stderr.trim_end(),
        format!("Signed in as ada on {} (profile {LOCAL}).", first.url())
    );
    assert_eq!(config(&q)["contexts"][LOCAL]["token"], "qk_newer");

    // A profile renamed by its owner is still the one its server signs in to.
    assert_eq!(q.run(&["profile", "rename", &second_name, "lab"]).code, 0);
    let r = sign_in(&q, &second.url(), "qk_second_again", &["--no-use"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let c = config(&q);
    assert_eq!(c["contexts"].as_object().unwrap().len(), 2);
    assert_eq!(c["contexts"]["lab"]["token"], "qk_second_again");
    assert_eq!(c["current"], LOCAL);
}

/// A name the person gives is obeyed, and only that can point a profile at another server.
#[test]
fn a_sign_in_with_a_named_profile_goes_there() {
    let first = Fake::start();
    first.ok("GET", "/auth/me", me("ada", &["read"]));
    let second = Fake::start();
    second.ok("GET", "/auth/me", me("grace", &["read"]));
    let mut q = Quark::bare();

    let r = sign_in(&q, &first.url(), "qk_work", &["--profile", "work"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stderr.trim_end(),
        format!(
            "Signed in as ada on {} (new profile work, now current).",
            first.url()
        )
    );
    // Two accounts on one server: a second name for the same address.
    let r = sign_in(
        &q,
        &first.url(),
        "qk_admin",
        &["--profile", "admin", "--no-use"],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let c = config(&q);
    assert_eq!(c["contexts"]["work"]["token"], "qk_work");
    assert_eq!(c["contexts"]["admin"]["token"], "qk_admin");
    assert_eq!(c["current"], "work");

    // Naming an existing profile for another server replaces it, and the line says so.
    let r = sign_in(&q, &second.url(), "qk_moved", &["--profile", "admin"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stderr.trim_end(),
        format!(
            "Signed in as grace on {} (profile admin, now current). The profile pointed at {} before; the token for it was forgotten here, not revoked.",
            second.url(),
            first.url()
        )
    );
    let c = config(&q);
    assert_eq!(c["contexts"]["admin"]["server"], second.url());
    assert_eq!(c["contexts"]["admin"]["token"], "qk_moved");
    assert_eq!(c["contexts"]["work"]["token"], "qk_work");

    // A name that cannot be a profile's is refused before anything is sent.
    let before = second.seen().len();
    let r = sign_in(&q, &second.url(), "qk_x", &["--profile", "Not A Name"]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    assert_eq!(second.seen().len(), before);

    // QUARK_PROFILE is where this shell works, not an order to overwrite: a profile it names
    // that belongs to another server is left alone, and the new server gets its own.
    let third = Fake::start();
    third.ok("GET", "/auth/me", me("linus", &["read"]));
    q.set("QUARK_PROFILE", "work");
    let r = sign_in(&q, &third.url(), "qk_third", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let c = config(&q);
    assert_eq!(c["contexts"]["work"]["server"], first.url());
    assert_eq!(c["contexts"]["work"]["token"], "qk_work");
    assert_eq!(c["contexts"][LOCAL]["token"], "qk_third");
    assert_eq!(c["current"], LOCAL);
    assert!(
        r.stderr.contains(
            "warning: QUARK_PROFILE is set to work, so commands in this shell still use profile work."
        ),
        "{}",
        r.stderr
    );
    // When it names a profile that is not there yet, the sign-in makes it.
    q.set("QUARK_PROFILE", "fresh");
    let fourth = Fake::start();
    fourth.ok("GET", "/auth/me", me("ada", &["read"]));
    let r = sign_in(&q, &fourth.url(), "qk_fresh", &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(config(&q)["contexts"]["fresh"]["token"], "qk_fresh");
}

/// What `current` becomes when the current profile is renamed or removed.
#[test]
fn renaming_and_removing_the_current_profile() {
    let a = Fake::start();
    a.ok("GET", "/queue", json!(["a"]));
    let b = Fake::start();
    b.ok("GET", "/queue", json!(["b"]));
    let mut q = Quark::bare();
    q.set("QUARK_TOKEN", "qk_env");
    assert_eq!(
        q.run(&["profile", "add", "a", "--server", &a.url()]).code,
        0
    );
    assert_eq!(
        q.run(&["profile", "add", "b", "--server", &b.url()]).code,
        0
    );
    assert_eq!(config(&q)["current"], "a");

    // Renamed, the current profile is still the current profile.
    let r = q.run(&["profile", "rename", "a", "work"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.json(),
        json!({"profile": "work", "context": "work", "current": "work"})
    );
    let c = config(&q);
    assert_eq!(c["current"], "work");
    assert_eq!(c["contexts"]["work"]["server"], a.url());
    assert!(c["contexts"].get("a").is_none());
    assert_eq!(q.run(&["queue"]).json(), json!(["a"]));

    // Renaming another profile leaves the current one alone.
    assert_eq!(q.run(&["profile", "rename", "b", "lab"]).code, 0);
    assert_eq!(config(&q)["current"], "work");

    let taken = q.run(&["profile", "rename", "lab", "work"]);
    assert_eq!(taken.code, exit::CONFLICT, "{}", taken.stderr);
    assert_eq!(
        taken.error()["message"],
        "There is already a profile named \"work\"."
    );
    assert_eq!(
        q.run(&["profile", "rename", "gone", "x"]).code,
        exit::NOT_FOUND
    );
    assert_eq!(
        q.run(&["profile", "rename", "lab", "Lab"]).code,
        exit::USAGE
    );
    assert_eq!(
        q.run(&["profile", "rename", "lab", "lab"]).code,
        exit::USAGE
    );
    let c = config(&q);
    assert_eq!(
        c["contexts"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["lab", "work"],
        "a refused rename changes nothing"
    );

    // Removed, the current profile leaves no profile current: the command does not move to
    // another server by itself.
    let r = q.run(&["profile", "remove", "work", "-o", "table"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        "Removed profile work. Its token was not revoked; quark token delete does that. No profile is current now: choose one with quark profile use <name>.\n"
    );
    let c = config(&q);
    assert!(c.get("current").is_none(), "{c}");
    assert!(c["contexts"].get("lab").is_some());

    let r = q.run(&["queue"]);
    assert_eq!(r.code, exit::UNAUTHENTICATED);
    assert_eq!(r.error()["message"], "No profile is selected.");
    assert_eq!(
        r.error()["hint"],
        "Choose one with quark profile use <name>, or pass --profile <name>. Known profiles: lab."
    );
    assert!(
        b.seen().is_empty(),
        "nothing went to the profile that was left"
    );
    let r = q.run(&["profile", "current"]);
    assert_eq!(r.code, exit::NOT_FOUND);
    assert_eq!(r.stdout, "");
    let list = q.run(&["profile", "list"]);
    assert_eq!(list.json()["current"], Value::Null);
    assert_eq!(list.json()["items"][0]["current"], false);

    // Choosing again is one command; naming a profile for one command works without it.
    assert_eq!(q.run(&["queue", "--profile", "lab"]).json(), json!(["b"]));
    assert_eq!(q.run(&["profile", "use", "lab"]).code, 0);
    assert_eq!(q.run(&["queue"]).json(), json!(["b"]));

    // Removing the last profile says nothing about choosing another.
    let r = q.run(&["profile", "remove", "lab", "-o", "table"]);
    assert_eq!(
        r.stdout,
        "Removed profile lab. Its token was not revoked; quark token delete does that.\n"
    );
    assert_eq!(q.run(&["profile", "remove", "lab"]).code, exit::NOT_FOUND);
}

#[test]
fn listing_profiles_never_shows_a_token() {
    let a = Fake::start();
    a.ok("GET", "/auth/me", me("ada", &["read"]));
    let b = Fake::start();
    let mut q = Quark::bare();

    let empty = q.run(&["profile", "list"]);
    assert_eq!(empty.json(), json!({"current": null, "items": []}));
    assert_eq!(
        q.run(&["profile", "list", "-o", "table"]).stdout,
        "No profiles. Add one with quark auth login --server <url>.\n"
    );

    assert_eq!(
        sign_in(&q, &a.url(), "qk_secret_token", &["--profile", "work"]).code,
        0
    );
    assert_eq!(
        q.run(&["profile", "add", "lab", "--server", &b.url()]).code,
        0
    );

    let list = q.run(&["profile", "list"]);
    assert_eq!(list.code, 0, "{}", list.stderr);
    assert_eq!(
        list.json(),
        json!({"current": "work", "items": [
            {"name": "lab", "server": b.url(), "username": null, "current": false, "signed_in": false},
            {"name": "work", "server": a.url(), "username": "ada", "current": true, "signed_in": true},
        ]})
    );
    let table = q.run(&["profile", "list", "-o", "table"]);
    let rows: Vec<Vec<&str>> = table
        .stdout
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(rows[0], ["NAME", "SERVER", "USER", "SIGNED", "IN"]);
    assert_eq!(rows[1], ["lab", b.url().as_str(), "-", "no"]);
    assert_eq!(rows[2], ["*", "work", a.url().as_str(), "ada", "yes"]);
    for format in ["json", "yaml", "table", "name"] {
        let r = q.run(&["profile", "list", "-o", format]);
        assert_eq!(r.code, 0, "{format}: {}", r.stderr);
        assert!(
            !r.stdout.contains("qk_secret_token") && !r.stderr.contains("qk_secret_token"),
            "{format}: {}",
            r.stdout
        );
    }
    assert_eq!(
        q.run(&["profile", "list", "-o", "name"]).stdout,
        "lab\nwork\n"
    );

    // The list marks the profile in use here, which the environment can change.
    q.set("QUARK_PROFILE", "lab");
    let list = q.run(&["profile", "list"]);
    assert_eq!(list.json()["current"], "lab");
    assert_eq!(list.json()["items"][0]["current"], true);
    assert_eq!(list.json()["items"][1]["current"], false);
    q.set("QUARK_PROFILE", "typo");
    let list = q.run(&["profile", "list"]);
    assert_eq!(list.code, 0);
    assert_eq!(list.json()["current"], Value::Null);
    assert!(
        list.stderr
            .contains("QUARK_PROFILE names \"typo\", which is not a profile."),
        "{}",
        list.stderr
    );
}

#[test]
fn the_current_profile_prints_as_one_bare_line() {
    let a = Fake::start();
    a.ok("GET", "/auth/me", me("ada", &["read"]));
    let mut q = Quark::bare();

    let none = q.run(&["profile", "current"]);
    assert_eq!(none.code, exit::NOT_FOUND);
    assert_eq!(none.stdout, "");
    assert_eq!(none.error()["message"], "No profile is selected.");

    assert_eq!(
        sign_in(&q, &a.url(), "qk_a", &["--profile", "work"]).code,
        0
    );
    assert_eq!(
        q.run(&[
            "profile",
            "add",
            "lab",
            "--server",
            "https://quark.example.com"
        ])
        .code,
        0
    );
    // Through a pipe, where other commands print JSON, this one still prints the name.
    let r = q.run(&["profile", "current"]);
    assert_eq!(
        (r.code, r.stdout.as_str(), r.stderr.as_str()),
        (0, "work\n", "")
    );
    assert_eq!(
        q.run(&["profile", "current", "-o", "name"]).stdout,
        "work\n"
    );
    assert_eq!(
        q.run(&["profile", "current", "--json"]).json(),
        json!({"name": "work", "server": a.url(), "username": "ada", "signed_in": true})
    );
    q.set("QUARK_PROFILE", "lab");
    assert_eq!(q.run(&["profile", "current"]).stdout, "lab\n");
    q.set("QUARK_PROFILE", "typo");
    assert_eq!(q.run(&["profile", "current"]).code, exit::NOT_FOUND);
}

/// `auth status`, `whoami` and `doctor` name the profile.
#[test]
fn status_whoami_and_doctor_say_which_profile() {
    let fake = Fake::start();
    fake.ok("GET", "/auth/me", me("ada", &["read", "write", "registry"]));
    fake.ok("GET", "/healthz", json!({"status": "ok"}));
    fake.ok("GET", "/info", info());
    let q = Quark::bare();
    assert_eq!(
        sign_in(&q, &fake.url(), "qk_a", &["--profile", "work"]).code,
        0
    );

    // A table's rows, with the padding between key and value squeezed to one space.
    let rows = |text: &str| -> Vec<String> {
        text.lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    };
    let status = q.run(&["auth", "status", "-o", "table"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    let status_rows = rows(&status.stdout);
    assert_eq!(
        status_rows[..4],
        [
            format!("server: {} (from profile work)", fake.url()),
            "profile: work".to_string(),
            "user: ada (member)".to_string(),
            "token: from profile work".to_string(),
        ],
        "{}",
        status.stdout
    );
    assert!(!status.stdout.contains("context"), "{}", status.stdout);

    let whoami = q.run(&["whoami", "-o", "table"]);
    assert_eq!(whoami.code, 0, "{}", whoami.stderr);
    assert_eq!(
        rows(&whoami.stdout)[..3],
        [
            format!("server: {}", fake.url()),
            "profile: work".to_string(),
            "user: ada (Ada)".to_string(),
        ],
        "{}",
        whoami.stdout
    );
    // JSON stays the API's own document.
    assert_eq!(
        q.run(&["whoami"]).json(),
        me("ada", &["read", "write", "registry"])
    );

    let doctor = q.run(&["doctor"]);
    let checks = doctor.json()["checks"].clone();
    let message = |name: &str| {
        checks
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("no {name} check in {checks}"))["message"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        message("server"),
        format!("{} is up (from profile work).", fake.url())
    );
    assert_eq!(
        message("auth"),
        "Signed in as ada (token from profile work)."
    );
    assert!(!doctor.stdout.contains("context"), "{}", doctor.stdout);

    // From the environment, the words are the variables', and no profile is claimed.
    let env = Quark::new(&fake);
    let whoami = env.run(&["whoami", "-o", "table"]);
    assert!(!whoami.stdout.contains("profile:"), "{}", whoami.stdout);
    let status = env.run(&["auth", "status"]);
    assert_eq!(status.json()["profile"], Value::Null);
    assert_eq!(status.json()["context"], Value::Null);
    assert_eq!(status.json()["server_source"], "QUARK_SERVER");
}

#[test]
fn device_flow_signs_in_once_the_code_is_confirmed() {
    let fake = Fake::start();
    fake.ok(
        "POST",
        "/auth/device",
        json!({"device_code": "dev-secret", "user_code": "WXYZ-2345", "verification_url": format!("{}/device?code=WXYZ-2345", fake.url()), "expires_in": 60, "interval": 1}),
    );
    let approved = json!({"status": "approved", "username": "ada", "token": {
        "id": "t-4kz7n2qf8m", "name": "quark on test", "prefix": "qk_dev", "scopes": ["read", "write", "registry"],
        "created_at": "2026-01-05T09:00:00Z", "secret": "qk_device_token"}});
    fake.on(
        "POST",
        "/auth/device/token",
        vec![
            Reply::ok(json!({"status": "pending"})),
            Reply::error(429, "rate_limited", "Slow down."),
            Reply::ok(approved),
        ],
    );
    fake.ok("GET", "/auth/me", me("ada", &["read", "write", "registry"]));
    let mut q = Quark::bare();
    q.set("QUARK_RETRIES", "0");
    // `--name` is the older spelling of `--profile` here, kept working.
    let r = q.run(&["auth", "login", "--server", &fake.url(), "--name", "lab"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let device_line: Value =
        serde_json::from_str(r.stderr.lines().find(|l| l.contains("\"device\"")).unwrap()).unwrap();
    assert_eq!(device_line["device"]["user_code"], "WXYZ-2345");
    assert!(
        !r.stderr.contains("dev-secret") && !r.stdout.contains("dev-secret"),
        "the device code is never shown"
    );
    let start = &fake.requests("POST", "/auth/device")[0];
    assert_eq!(start.json()["scopes"], json!(["read", "write", "registry"]));
    assert!(
        start.json()["client_name"]
            .as_str()
            .unwrap()
            .starts_with("quark on ")
    );
    let polls = fake.requests("POST", "/auth/device/token");
    assert_eq!(polls.len(), 3);
    assert!(
        polls
            .iter()
            .all(|p| p.json()["device_code"] == "dev-secret")
    );
    let c = config(&q);
    assert_eq!(c["contexts"]["lab"]["token"], "qk_device_token");
    assert_eq!(c["current"], "lab");
}

#[test]
fn device_flow_denied_or_expired() {
    let fake = Fake::start();
    fake.ok("POST", "/auth/device", json!({"device_code": "d", "user_code": "AAAA-BBBB", "verification_url": "https://quark.example.com/device", "expires_in": 60, "interval": 1}));
    fake.ok("POST", "/auth/device/token", json!({"status": "denied"}));
    let q = Quark::bare();
    let r = q.run(&["auth", "login", "--server", &fake.url()]);
    assert_eq!(r.code, exit::FORBIDDEN);
    fake.ok("POST", "/auth/device/token", json!({"status": "expired"}));
    let r = q.run(&["auth", "login", "--server", &fake.url()]);
    assert_eq!(r.code, exit::UNAUTHENTICATED);
    assert!(
        !q.config_dir().join("config.json").exists(),
        "nothing was saved"
    );
}

#[test]
fn password_login_turns_the_session_into_a_token() {
    let fake = Fake::start();
    fake.on(
        "POST",
        "/auth/login",
        vec![
            Reply::ok(me("ada", &[]))
                .header("set-cookie", "quark_session=sess123; HttpOnly; Path=/")
                .header("set-cookie", "quark_csrf=csrf456; Path=/"),
        ],
    );
    fake.ok("POST", "/tokens", json!({"id": "t-4kz7n2qf8m", "name": "quark on test", "prefix": "qk_pw", "scopes": ["read", "write", "registry"], "created_at": "2026-01-05T09:00:00Z", "secret": "qk_minted"}));
    fake.ok("GET", "/auth/me", me("ada", &["read", "write", "registry"]));
    let q = Quark::bare();
    let r = q.run_with_stdin(
        &[
            "auth",
            "login",
            "--server",
            &fake.url(),
            "--username",
            "ada",
            "--password-stdin",
        ],
        "correct horse battery\n",
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let login = &fake.requests("POST", "/auth/login")[0];
    assert_eq!(
        login.json(),
        json!({"login": "ada", "password": "correct horse battery"})
    );
    let mint = &fake.requests("POST", "/tokens")[0];
    assert!(
        mint.header("cookie")
            .unwrap()
            .contains("quark_session=sess123")
    );
    assert_eq!(mint.header("x-quark-csrf"), Some("csrf456"));
    assert_eq!(mint.header("authorization"), None);
    assert_eq!(config(&q)["contexts"][LOCAL]["token"], "qk_minted");
}

/// Over HTTPS the server binds its cookies to its host with the `__Host-` prefix. The sign-in
/// reads those names too.
#[test]
fn password_login_reads_the_cookies_a_server_sets_over_https() {
    let fake = Fake::start();
    fake.on(
        "POST",
        "/auth/login",
        vec![
            Reply::ok(me("ada", &[]))
                .header(
                    "set-cookie",
                    "__Host-quark_session=sess123; Path=/; HttpOnly; Secure",
                )
                .header("set-cookie", "__Host-quark_csrf=csrf456; Path=/; Secure"),
        ],
    );
    fake.ok("POST", "/tokens", json!({"id": "t-4kz7n2qf8m", "name": "quark on test", "prefix": "qk_pw", "scopes": ["read", "write", "registry"], "created_at": "2026-01-05T09:00:00Z", "secret": "qk_minted"}));
    fake.ok("GET", "/auth/me", me("ada", &["read", "write", "registry"]));
    let q = Quark::bare();
    let r = q.run_with_stdin(
        &[
            "auth",
            "login",
            "--server",
            &fake.url(),
            "--username",
            "ada",
            "--password-stdin",
        ],
        "correct horse battery\n",
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let mint = &fake.requests("POST", "/tokens")[0];
    assert!(
        mint.header("cookie")
            .unwrap()
            .contains("__Host-quark_session=sess123")
    );
    assert_eq!(mint.header("x-quark-csrf"), Some("csrf456"));
    assert_eq!(config(&q)["contexts"][LOCAL]["token"], "qk_minted");
}

/// A second sign-in from the same machine finds the first one's token still there under the
/// default name. It takes the next free name instead of stopping.
#[test]
fn signing_in_again_from_one_machine_takes_the_next_token_name() {
    let fake = Fake::start();
    fake.on(
        "POST",
        "/auth/login",
        vec![
            Reply::ok(me("ada", &[]))
                .header("set-cookie", "quark_session=sess123; HttpOnly; Path=/")
                .header("set-cookie", "quark_csrf=csrf456; Path=/"),
        ],
    );
    let taken = || Reply::error(409, "conflict", "You already have a token called that.");
    fake.on(
        "POST",
        "/tokens",
        vec![
            taken(),
            taken(),
            Reply::ok(json!({"id": "t-4kz7n2qf8m", "name": "quark on test-3", "prefix": "qk_pw", "scopes": ["read", "write", "registry"], "created_at": "2026-01-05T09:00:00Z", "secret": "qk_minted"})),
        ],
    );
    fake.ok("GET", "/auth/me", me("ada", &["read", "write", "registry"]));
    let login = |q: &Quark, extra: &[&str]| {
        let url = fake.url();
        let mut args = vec![
            "auth",
            "login",
            "--server",
            url.as_str(),
            "--username",
            "ada",
            "--password-stdin",
        ];
        args.extend_from_slice(extra);
        q.run_with_stdin(&args, "correct horse battery\n")
    };
    let q = Quark::bare();
    let r = login(&q, &[]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let names: Vec<String> = fake
        .requests("POST", "/tokens")
        .iter()
        .map(|m| m.json()["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert_eq!(names[1], format!("{}-2", names[0]));
    assert_eq!(names[2], format!("{}-3", names[0]));
    assert_eq!(config(&q)["contexts"][LOCAL]["token"], "qk_minted");

    // A name the person chose is theirs to change: that conflict is reported.
    let fake = Fake::start();
    fake.on(
        "POST",
        "/auth/login",
        vec![
            Reply::ok(me("ada", &[]))
                .header("set-cookie", "quark_session=sess123; HttpOnly; Path=/")
                .header("set-cookie", "quark_csrf=csrf456; Path=/"),
        ],
    );
    fake.on("POST", "/tokens", vec![taken()]);
    let q = Quark::bare();
    let url = fake.url();
    let r = q.run_with_stdin(
        &[
            "auth",
            "login",
            "--server",
            url.as_str(),
            "--username",
            "ada",
            "--password-stdin",
            "--client-name",
            "laptop",
        ],
        "correct horse battery\n",
    );
    assert_eq!(r.code, exit::CONFLICT, "{}", r.stderr);
    assert_eq!(fake.requests("POST", "/tokens").len(), 1);
}

#[test]
fn logout_revokes_and_forgets() {
    let fake = Fake::start();
    fake.ok("GET", "/auth/me", me("ada", &["read"]));
    fake.on("DELETE", "/tokens/t-4kz7n2qf8m", vec![Reply::empty(204)]);
    let q = Quark::bare();
    assert_eq!(
        q.run_with_stdin(
            &["auth", "login", "--server", &fake.url(), "--token-stdin"],
            "qk_x"
        )
        .code,
        0
    );
    let r = q.run(&["auth", "logout"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.json(),
        json!({"profile": LOCAL, "context": LOCAL, "server": fake.url(), "revoked": true})
    );
    assert_eq!(fake.requests("DELETE", "/tokens/t-4kz7n2qf8m").len(), 1);
    let c = config(&q);
    assert!(c["contexts"][LOCAL].get("token").is_none());
    assert_eq!(
        c["contexts"][LOCAL]["server"],
        fake.url(),
        "the profile stays, signed out"
    );
    assert_eq!(q.run(&["auth", "token"]).code, exit::UNAUTHENTICATED);
    // Signed out, there is nothing left to sign out of.
    let again = q.run(&["auth", "logout"]);
    assert_eq!(again.code, exit::USAGE);
    assert_eq!(
        again.error()["message"],
        format!(
            "No sign-in to {} is saved here, so there is nothing to sign out of.",
            fake.url()
        )
    );

    // A token from the environment is not this command's to sign out of.
    let r = Quark::new(&fake).run(&["auth", "logout"]);
    assert_eq!(r.code, exit::USAGE);
}

// ---------------------------------------------------------------------------------------------
// One request per command
// ---------------------------------------------------------------------------------------------

/// Each command sends the request its route says. JSON mode prints whatever came back, so the
/// replies here only need the right shape where the command reads them.
#[test]
fn commands_send_their_requests() {
    let fake = Fake::start();
    let any = json!({"ok": true});
    let cases: Vec<(Vec<&str>, &str, String, Value)> = vec![
        (
            vec!["job", "events", JOB],
            "GET",
            format!("/jobs/{JOB}/events"),
            json!([]),
        ),
        (
            vec!["job", "hold", JOB],
            "PATCH",
            format!("/jobs/{JOB}"),
            job(JOB, "train", "queued"),
        ),
        (
            vec!["job", "release", JOB],
            "PATCH",
            format!("/jobs/{JOB}"),
            job(JOB, "train", "queued"),
        ),
        (
            vec!["job", "priority", JOB, "urgent"],
            "PATCH",
            format!("/jobs/{JOB}"),
            job(JOB, "train", "queued"),
        ),
        (
            vec!["job", "after", JOB, OTHER],
            "PATCH",
            format!("/jobs/{JOB}"),
            job(JOB, "train", "queued"),
        ),
        (
            vec!["job", "retry", JOB],
            "POST",
            format!("/jobs/{JOB}/retry"),
            job(OTHER, "train", "queued"),
        ),
        (
            vec!["job", "delete", JOB, "--yes"],
            "DELETE",
            format!("/jobs/{JOB}"),
            Value::Null,
        ),
        (
            vec!["queue", "--pool", "gpu"],
            "GET",
            "/queue".into(),
            json!([]),
        ),
        (
            vec!["service", "list"],
            "GET",
            "/services".into(),
            page(vec![], None),
        ),
        (
            vec!["service", "get", "demo"],
            "GET",
            "/services/demo".into(),
            any.clone(),
        ),
        (
            vec!["service", "events", "demo"],
            "GET",
            "/services/demo/events".into(),
            json!([]),
        ),
        (
            vec!["service", "stop", "demo"],
            "POST",
            "/services/demo/stop".into(),
            any.clone(),
        ),
        (
            vec!["service", "start", "demo"],
            "POST",
            "/services/demo/start".into(),
            any.clone(),
        ),
        (
            vec!["service", "restart", "demo"],
            "POST",
            "/services/demo/restart".into(),
            any.clone(),
        ),
        (
            vec!["service", "extend", "demo", "4h"],
            "PATCH",
            "/services/demo".into(),
            any.clone(),
        ),
        (
            vec!["service", "delete", "demo", "--yes"],
            "DELETE",
            "/services/demo".into(),
            Value::Null,
        ),
        (
            vec!["pipeline", "list"],
            "GET",
            "/pipelines".into(),
            page(vec![], None),
        ),
        (
            vec!["pipeline", "get", "sweep"],
            "GET",
            "/pipelines/sweep".into(),
            any.clone(),
        ),
        (
            vec!["pipeline", "cancel", "sweep", "--yes"],
            "POST",
            "/pipelines/sweep/cancel".into(),
            any.clone(),
        ),
        (
            vec!["pipeline", "delete", "sweep", "--yes"],
            "DELETE",
            "/pipelines/sweep".into(),
            Value::Null,
        ),
        (
            vec!["image", "list", "--user", "ada"],
            "GET",
            "/images".into(),
            page(vec![], None),
        ),
        (
            vec!["image", "get", "ada/train"],
            "GET",
            "/images/ada/train".into(),
            any.clone(),
        ),
        (
            vec!["image", "tags", "ada/train"],
            "GET",
            "/images/ada/train/tags".into(),
            json!([]),
        ),
        (
            vec!["image", "delete", "ada/train:1", "--yes"],
            "DELETE",
            "/images/ada/train/tags/1".into(),
            Value::Null,
        ),
        (
            vec!["image", "delete", "ada/train", "--yes"],
            "DELETE",
            "/images/ada/train".into(),
            Value::Null,
        ),
        (
            vec!["image", "retention", "ada/train", "--clear"],
            "PUT",
            "/images/ada/train/retention".into(),
            any.clone(),
        ),
        (
            vec!["registry", "status"],
            "GET",
            "/registry".into(),
            any.clone(),
        ),
        (
            vec!["registry", "gc"],
            "POST",
            "/registry/gc".into(),
            any.clone(),
        ),
        (vec!["secret", "list"], "GET", "/secrets".into(), json!([])),
        (
            vec!["secret", "delete", "hf-token", "--yes"],
            "DELETE",
            "/secrets/hf-token".into(),
            Value::Null,
        ),
        (vec!["volume", "list"], "GET", "/volumes".into(), json!([])),
        (
            vec!["volume", "delete", "data", "--yes"],
            "DELETE",
            "/volumes/data".into(),
            Value::Null,
        ),
        (
            vec!["dashboard", "list"],
            "GET",
            "/dashboards".into(),
            json!([]),
        ),
        (
            vec!["dashboard", "get", "train"],
            "GET",
            "/dashboards/train".into(),
            any.clone(),
        ),
        (
            vec!["dashboard", "delete", "train", "--yes"],
            "DELETE",
            "/dashboards/train".into(),
            Value::Null,
        ),
        (
            vec!["control", "list"],
            "GET",
            "/controls".into(),
            json!([]),
        ),
        (
            vec!["control", "get", "demo"],
            "GET",
            "/controls/demo".into(),
            any.clone(),
        ),
        (
            vec!["control", "delete", "demo", "--yes"],
            "DELETE",
            "/controls/demo".into(),
            Value::Null,
        ),
        (
            vec!["metrics", "query", "up", "--since", "1h"],
            "POST",
            "/metrics/query".into(),
            any.clone(),
        ),
        (
            vec!["integration", "list"],
            "GET",
            "/integrations".into(),
            json!([]),
        ),
        (
            vec!["integration", "get", "int-4kz7n2qf8m"],
            "GET",
            "/integrations/int-4kz7n2qf8m".into(),
            any.clone(),
        ),
        (
            vec!["integration", "remove", "int-4kz7n2qf8m", "--yes"],
            "DELETE",
            "/integrations/int-4kz7n2qf8m".into(),
            Value::Null,
        ),
        (vec!["node", "list"], "GET", "/nodes".into(), json!([])),
        (
            vec!["node", "get", "worker-1"],
            "GET",
            "/nodes/worker-1".into(),
            any.clone(),
        ),
        (
            vec!["node", "set", "worker-1", "--schedulable", "false"],
            "PATCH",
            "/nodes/worker-1".into(),
            any.clone(),
        ),
        (vec!["capacity"], "GET", "/capacity".into(), any.clone()),
        (vec!["usage"], "GET", "/usage".into(), any.clone()),
        (
            vec!["usage", "--users"],
            "GET",
            "/usage/users".into(),
            json!([]),
        ),
        (
            vec!["usage", "--nodes"],
            "GET",
            "/usage/nodes".into(),
            json!([]),
        ),
        (
            vec!["usage", "--by", "kind"],
            "GET",
            "/usage/series".into(),
            any.clone(),
        ),
        (
            vec!["user", "list"],
            "GET",
            "/users".into(),
            page(vec![], None),
        ),
        (
            vec!["user", "get", "grace"],
            "GET",
            "/users/grace".into(),
            any.clone(),
        ),
        (
            vec!["user", "create", "grace", "--role", "member"],
            "POST",
            "/users".into(),
            any.clone(),
        ),
        (
            vec!["user", "update", "grace", "--role", "admin"],
            "PATCH",
            "/users/grace".into(),
            any.clone(),
        ),
        (
            vec!["user", "disable", "grace", "--yes"],
            "PATCH",
            "/users/grace".into(),
            any.clone(),
        ),
        (
            vec!["user", "enable", "grace"],
            "PATCH",
            "/users/grace".into(),
            any.clone(),
        ),
        (
            vec!["user", "delete", "grace", "--yes"],
            "DELETE",
            "/users/grace".into(),
            Value::Null,
        ),
        (
            vec!["user", "invite", "grace"],
            "POST",
            "/users/grace/invite".into(),
            any.clone(),
        ),
        (
            vec!["user", "directory"],
            "GET",
            "/directory".into(),
            json!([]),
        ),
        (
            vec!["settings", "get"],
            "GET",
            "/settings".into(),
            any.clone(),
        ),
        (
            vec!["audit", "--actor", "ada"],
            "GET",
            "/audit".into(),
            page(vec![], None),
        ),
        (
            vec!["token", "list"],
            "GET",
            "/tokens".into(),
            page(vec![], None),
        ),
        (
            vec!["token", "delete", "t-4kz7n2qf8m", "--yes"],
            "DELETE",
            "/tokens/t-4kz7n2qf8m".into(),
            Value::Null,
        ),
        (
            vec!["whoami"],
            "GET",
            "/auth/me".into(),
            me("ada", &["read"]),
        ),
        (
            vec!["api", "GET", "/queue", "-q", "pool=gpu"],
            "GET",
            "/queue".into(),
            json!([]),
        ),
    ];
    let q = Quark::new(&fake);
    for (args, method, path, reply) in cases {
        let r = if reply.is_null() {
            Reply::empty(204)
        } else {
            Reply::ok(reply)
        };
        fake.on(method, &path, vec![r]);
        let before = fake.requests(method, &path).len();
        let out = q.run(&args);
        assert_eq!(out.code, 0, "quark {}: {}", args.join(" "), out.stderr);
        assert_eq!(
            fake.requests(method, &path).len(),
            before + 1,
            "quark {} did not send {method} {path}",
            args.join(" ")
        );
    }
    // Bodies of a few that carry one.
    let patches = fake.requests("PATCH", &format!("/jobs/{JOB}"));
    assert_eq!(patches[0].json(), json!({"held": true}));
    assert_eq!(patches[1].json(), json!({"held": false}));
    assert_eq!(patches[2].json(), json!({"priority": "urgent"}));
    assert_eq!(patches[3].json(), json!({"after": [OTHER]}));
    assert_eq!(
        fake.requests("PATCH", "/services/demo")[0].json(),
        json!({"extend": 14400})
    );
    assert_eq!(
        fake.requests("PATCH", "/nodes/worker-1")[0].json(),
        json!({"schedulable": false})
    );
    assert_eq!(
        fake.requests("PUT", "/images/ada/train/retention")[0].json(),
        Value::Null
    );
    let users = fake.requests("PATCH", "/users/grace");
    assert_eq!(users[0].json(), json!({"role": "admin"}));
    assert_eq!(users[1].json(), json!({"status": "disabled"}));
    assert_eq!(users[2].json(), json!({"status": "active"}));
    assert!(
        fake.requests("POST", "/users")[0]
            .header("idempotency-key")
            .is_some()
    );
    assert_eq!(
        fake.requests("GET", "/usage/series")[0]
            .param("group")
            .as_deref(),
        Some("kind")
    );
    assert_eq!(
        fake.requests("GET", "/queue")[1].param("pool").as_deref(),
        Some("gpu")
    );
}

/// A dry run of a change asks the server about the change itself, so the estimate counts what
/// the service already holds; it never pretends to create a second service of the same name.
#[test]
fn service_change_dry_run_patches_with_dry_run() {
    let fake = Fake::start();
    fake.ok("GET", "/services/demo", service("demo", "running"));
    fake.ok("PATCH", "/services/s-4kz7n2qf8m", estimate(true, vec![]));
    let q = Quark::new(&fake);
    let r = q.run(&["service", "scale", "demo", "3", "--dry-run", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let p = &fake.requests("PATCH", "/services/s-4kz7n2qf8m")[0];
    assert_eq!(p.param("dry_run").as_deref(), Some("true"));
    assert_eq!(p.json()["replicas"], 3);
    assert!(fake.requests("POST", "/services").is_empty());
    assert_eq!(r.json()["service"], "s-4kz7n2qf8m");
    assert_eq!(r.json()["estimate"]["schedulable"], true);

    // The server's refusal is the command's failure, not a warning beside a made-up success.
    let fake = Fake::start();
    fake.ok("GET", "/services/demo", service("demo", "running"));
    fake.on(
        "PATCH",
        "/services/s-4kz7n2qf8m",
        vec![Reply::error(
            429,
            "quota_exceeded",
            "That would pass the weekly limit.",
        )],
    );
    let q = Quark::new(&fake);
    let r = q.run(&["service", "scale", "demo", "30", "--dry-run", "--json"]);
    assert_eq!(r.code, exit::LIMIT, "{}", r.stderr);
}

#[test]
fn service_create_and_apply_dry_runs() {
    let fake = Fake::start();
    fake.ok("POST", "/services", estimate(true, vec![]));
    let q = Quark::new(&fake);
    let r = q.run(&[
        "service",
        "create",
        "--name",
        "demo",
        "--image",
        "ada/demo:1",
        "--port",
        "8080",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
        "--ttl",
        "2h",
        "--dry-run",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let s = &fake.requests("POST", "/services")[0];
    assert_eq!(s.param("dry_run").as_deref(), Some("true"));
    assert_eq!(s.json()["port"], 8080);
    assert_eq!(s.json()["ttl"], 7200);

    let manifest = support::write(
        q.home.path(),
        "sweep.yaml",
        "pipeline: sweep\njobs:\n  - name: prep\n    image: ada/prep:1\n    resources: {cpu: \"1\", memory: 1Gi}\n  - name: train\n    image: ada/train:1\n    after: [prep]\n    resources: {cpu: \"4\", memory: 16Gi}\n",
    );
    fake.ok("POST", "/apply", json!({"jobs": [{"name": "prep", "estimate": estimate(true, vec![])}, {"name": "train", "estimate": estimate(true, vec![])}], "services": [], "max_cost": 32.0, "service_rate": 0.0, "ok": true}));
    let r = q.run(&["apply", "-f", manifest.to_str().unwrap(), "--dry-run"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let a = &fake.requests("POST", "/apply")[0];
    assert_eq!(a.param("dry_run").as_deref(), Some("true"));
    assert_eq!(a.json()["jobs"][1]["after"], json!(["prep"]));

    let broken = support::write(
        q.home.path(),
        "broken.yaml",
        "jobs:\n  - name: x\n    image: y\n    after: [missing]\n    resources: {cpu: \"1\", memory: 1Gi}\n",
    );
    let r = q.run(&["apply", "-f", broken.to_str().unwrap()]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    assert_eq!(
        fake.requests("POST", "/apply").len(),
        1,
        "a broken manifest is not sent"
    );
}

// ---------------------------------------------------------------------------------------------
// Local commands
// ---------------------------------------------------------------------------------------------

#[test]
fn explain_lists_and_prints_topics() {
    let q = Quark::bare();
    let list = q.run(&["explain"]);
    assert_eq!(list.code, 0);
    let names: Vec<String> = list.json()["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"job-spec".to_string()) && names.contains(&"exit-codes".to_string()));
    let cu = q.run(&["explain", "cu", "-o", "table"]);
    assert!(cu.stdout.starts_with("COMPUTE UNITS"), "{}", cu.stdout);
    assert_eq!(
        q.run(&["explain", "exit-codes"]).json()["name"],
        "exit-codes"
    );
    assert_eq!(q.run(&["explain", "nothing"]).code, exit::USAGE);
}

#[test]
fn version_and_completion_work_offline() {
    let q = Quark::bare();
    let v = q.run(&["version", "--client"]);
    assert_eq!(v.code, 0);
    assert_eq!(v.json()["client"]["version"], env!("CARGO_PKG_VERSION"));
    let z = q.run(&["completion", "zsh"]);
    assert_eq!(z.code, 0);
    assert!(z.stdout.contains("#compdef quark"));
}

#[test]
fn doctor_skips_registry_advice_when_the_server_has_none() {
    let fake = Fake::start();
    let mut server = info();
    server["features"]["registry"] = json!(false);
    fake.on("GET", "/healthz", vec![Reply::text(200, "ok")]);
    fake.ok("GET", "/info", server);
    fake.ok("GET", "/auth/me", me("ada", &["read", "write"]));
    let result = Quark::new(&fake).run(&["doctor"]);
    assert_eq!(result.code, 0, "{}", result.stderr);
    assert!(!result.stdout.contains("registry login"));
    assert!(!result.stdout.contains("no registry scope"));
}

#[test]
fn doctor_reports_each_check() {
    let fake = Fake::start();
    fake.on("GET", "/healthz", vec![Reply::text(200, "ok")]);
    fake.ok("GET", "/info", info());
    fake.ok("GET", "/auth/me", me("ada", &["read", "write"]));
    let r = Quark::new(&fake).run(&["doctor"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let v = r.json();
    assert_eq!(v["ok"], true);
    let checks = v["checks"].as_array().unwrap();
    let by = |n: &str| {
        checks
            .iter()
            .filter(|c| c["name"] == n)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(by("server")[0]["status"], "ok");
    assert_eq!(by("version")[0]["status"], "ok");
    assert_eq!(by("auth")[0]["status"], "ok");
    assert!(
        by("token").iter().any(|c| c["status"] == "warn"),
        "no registry scope is a warning"
    );

    fake.on(
        "GET",
        "/auth/me",
        vec![Reply::error(401, "unauthenticated", "Expired.")],
    );
    let r = Quark::new(&fake).run(&["doctor"]);
    assert_eq!(r.code, exit::UNAUTHENTICATED);
    assert_eq!(r.json()["ok"], false);
}

// ---------------------------------------------------------------------------------------------
// Tables for people
// ---------------------------------------------------------------------------------------------

fn service(name: &str, state: &str) -> Value {
    let v = json!({
        "id": "s-4kz7n2qf8m", "owner": "ada",
        "spec": {"name": name, "image": "ada/demo:1", "port": 8080, "resources": {"cpu": "1", "memory": "1Gi"}, "ttl": 7200},
        "state": state, "ready_replicas": 1,
        "urls": [{"url": format!("https://{name}-ada.quark.example.com"), "public": false}],
        "internal_address": format!("{name}.ada.svc:8080"), "image": "ada/demo:1",
        "expires_at": "2099-01-01T00:00:00Z", "cu": {"rate": 1.0, "reserved": 0.0, "used": 0.5},
        "created_at": "2026-01-05T09:00:00Z", "updated_at": "2026-01-05T09:00:00Z",
    });
    serde_json::from_value::<quark_model::Service>(v.clone()).expect("service fixture");
    v
}

/// One table case: the arguments, the method and path the fake answers, its answer, and the
/// words the table must show.
type TableCase<'a> = (Vec<&'a str>, &'a str, String, Value, Vec<&'a str>);

/// Each renderer turns its API document into a table with the fields a person looks for, and
/// never falls back to JSON for a well-formed answer.
#[test]
fn tables_show_what_matters() {
    let fake = Fake::start();
    let q = Quark::new(&fake);
    let window = |kind: &str| json!({"kind": kind, "start": "2026-01-05T00:00:00Z", "end": "2026-01-12T00:00:00Z", "used": 12.5, "reserved": 16.0, "limit": 1000.0, "remaining": 971.5});
    let cases: Vec<TableCase> = vec![
        (
            vec!["job", "get", JOB],
            "GET",
            format!("/jobs/{JOB}"),
            job(JOB, "train", "failed"),
            vec!["train", "failed", "exit_code", "ada/train:1"],
        ),
        (
            vec!["job", "events", JOB],
            "GET",
            format!("/jobs/{JOB}/events"),
            json!([{"at": "2026-01-05T09:00:00Z", "kind": "queued", "message": "Waiting for room."}, {"at": "2026-01-05T09:01:00Z", "kind": "started", "message": "Running on worker-1."}]),
            vec!["queued", "Waiting for room.", "started"],
        ),
        (
            vec!["queue"],
            "GET",
            "/queue".into(),
            json!({"running": [job(JOB, "train", "running")], "waiting": [{"position": 1, "job": job(OTHER, "eval", "queued")}]}),
            vec!["train", "eval", "capacity"],
        ),
        (
            vec!["service", "list"],
            "GET",
            "/services".into(),
            page(vec![service("demo", "running")], None),
            vec!["demo", "running"],
        ),
        (
            vec!["service", "get", "demo"],
            "GET",
            "/services/demo".into(),
            service("demo", "running"),
            vec!["demo", "https://demo-ada.quark.example.com", "8080"],
        ),
        (
            vec!["secret", "list"],
            "GET",
            "/secrets".into(),
            json!([{"name": "hf-token", "owner": "ada", "created_at": "2026-01-05T09:00:00Z", "updated_at": "2026-01-05T09:00:00Z", "used_by": ["train"]}]),
            vec!["hf-token"],
        ),
        (
            vec!["volume", "list"],
            "GET",
            "/volumes".into(),
            json!([{"name": "data", "owner": "ada", "size": "50Gi", "created_at": "2026-01-05T09:00:00Z"}]),
            vec!["data", "50Gi"],
        ),
        (
            vec!["capacity"],
            "GET",
            "/capacity".into(),
            json!({"nodes": 3, "nodes_ready": 3, "schedulable": {"cpu": "48", "memory": "192Gi", "gpu": 2}, "allocated": {"cpu": "8", "memory": "32Gi"},
                "free": {"cpu": "40", "memory": "160Gi", "gpu": 2}, "largest_free": {"cpu": "16", "memory": "64Gi", "gpu": 1},
                "capacity_rate": 96.0, "rate": 16.0, "running_jobs": 2, "queued_jobs": 1, "services": 1, "week_used": 120.0, "month_used": 480.0}),
            vec!["40", "160Gi"],
        ),
        (
            vec!["audit"],
            "GET",
            "/audit".into(),
            page(
                vec![
                    json!({"id": 7, "at": "2026-01-05T09:00:00Z", "actor": "ada", "agent": "claude", "action": "job.cancel", "target": JOB, "outcome": "ok", "summary": "Cancelled the job train."}),
                ],
                None,
            ),
            vec!["ada", "job.cancel", "Cancelled the job train."],
        ),
        (
            vec!["whoami"],
            "GET",
            "/auth/me".into(),
            me("ada", &["read", "write"]),
            vec!["ada", "member"],
        ),
        (
            vec![
                "estimate",
                "--name",
                "t",
                "--image",
                "ada/train:1",
                "--cpu",
                "4",
                "--memory",
                "16Gi",
            ],
            "POST",
            "/estimate".into(),
            estimate(true, vec![]),
            vec!["8"],
        ),
        (
            vec!["usage"],
            "GET",
            "/usage".into(),
            json!({"week": window("week"), "month": window("month"), "rate": 8.0}),
            vec!["12.5", "1000"],
        ),
    ];
    for (args, method, path, reply, want) in cases {
        fake.on(method, &path, vec![Reply::ok(reply)]);
        let mut full = args.clone();
        full.extend(["-o", "table"]);
        let r = q.run(&full);
        assert_eq!(r.code, 0, "quark {}: {}", args.join(" "), r.stderr);
        let first = r.stdout.trim_start().chars().next().unwrap_or(' ');
        assert!(
            first != '{' && first != '[',
            "quark {} fell back to JSON:\n{}",
            args.join(" "),
            r.stdout
        );
        for w in want {
            assert!(
                r.stdout.contains(w),
                "quark {}: no {w:?} in\n{}",
                args.join(" "),
                r.stdout
            );
        }
    }
}

#[test]
fn submit_can_wait_for_the_job() {
    let fake = Fake::start();
    fake.ok("POST", "/jobs", job(JOB, "train", "queued"));
    fake.on(
        "GET",
        &format!("/jobs/{JOB}"),
        vec![
            Reply::ok(job(JOB, "train", "running")),
            Reply::ok(job(JOB, "train", "succeeded")),
        ],
    );
    let r = Quark::new(&fake).run(&[
        "job",
        "submit",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
        "--wait",
        "--timeout",
        "1m",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json()["state"], "succeeded");
}

#[test]
fn a_cloudflare_token_is_read_from_stdin_never_argv() {
    let fake = Fake::start();
    fake.ok(
        "POST",
        "/integrations/cloudflare",
        json!({"id": "int-4kz7n2qf8m"}),
    );
    let q = Quark::new(&fake);
    let r = q.run_with_stdin(
        &[
            "integration",
            "cloudflare",
            "add",
            "--name",
            "main",
            "--account-id",
            "acct",
            "--zone",
            "example.com",
            "--platform",
        ],
        "cf-secret-token\n",
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = &fake.requests("POST", "/integrations/cloudflare")[0];
    assert_eq!(seen.json()["api_token"], "cf-secret-token");
    assert_eq!(seen.json()["zone"], "example.com");
    assert_eq!(seen.param("scope").as_deref(), Some("platform"));
    assert!(seen.header("idempotency-key").is_some());
    let empty = q.run_with_stdin(
        &[
            "integration",
            "cloudflare",
            "add",
            "--name",
            "main",
            "--account-id",
            "acct",
            "--zone",
            "example.com",
        ],
        "  \n",
    );
    assert_eq!(empty.code, exit::USAGE);
}

#[test]
fn a_domain_made_outside_quark_needs_no_token_and_takes_one_only_off_argv() {
    let fake = Fake::start();
    fake.ok(
        "POST",
        "/integrations/domain",
        json!({"id": "int-4kz7n2qf8m"}),
    );
    let q = Quark::new(&fake);
    let base = [
        "integration",
        "domain",
        "add",
        "--name",
        "main",
        "--domain",
        "apps.example.com",
    ];

    // Without a token nothing is read from stdin and no token is sent.
    let r = q.run_with_stdin(&[&base[..], &["--platform"]].concat(), "ignored\n");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = &fake.requests("POST", "/integrations/domain")[0];
    assert_eq!(seen.json()["domain"], "apps.example.com");
    assert_eq!(seen.json().get("tunnel_token"), None);
    assert_eq!(seen.param("scope").as_deref(), Some("platform"));
    assert!(seen.header("idempotency-key").is_some());

    // From stdin, when asked.
    let r = q.run_with_stdin(
        &[&base[..], &["--tunnel-token-stdin"]].concat(),
        "tunnel-secret\n",
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = &fake.requests("POST", "/integrations/domain")[1];
    assert_eq!(seen.json()["tunnel_token"], "tunnel-secret");
    assert_eq!(seen.param("scope"), None);

    // From a file.
    let file = support::write(&q.config_dir(), "tunnel.token", "from-a-file\n");
    let r = q.run(&[&base[..], &["--tunnel-token-file", file.to_str().unwrap()]].concat());
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = &fake.requests("POST", "/integrations/domain")[2];
    assert_eq!(seen.json()["tunnel_token"], "from-a-file");

    // An empty token is a mistake, not "no token".
    let empty = q.run_with_stdin(&[&base[..], &["--tunnel-token-stdin"]].concat(), "  \n");
    assert_eq!(empty.code, exit::USAGE);
    assert_eq!(fake.requests("POST", "/integrations/domain").len(), 3);
}

#[test]
fn a_query_names_what_its_placeholders_stand_for() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/jobs",
        page(vec![job(JOB, "train", "running")], None),
    );
    fake.ok("POST", "/metrics/query", json!({"series": []}));
    let q = Quark::new(&fake);
    let r = q.run(&[
        "metrics",
        "query",
        r#"pod_memory_working_set_bytes{quark_id="$job"}"#,
        "--job",
        "train",
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = fake.requests("POST", "/metrics/query");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].param("job").as_deref(), Some(JOB));
    assert_eq!(seen[0].param("service"), None);
    assert_eq!(seen[0].param("pipeline"), None);
    // The query goes as written: the server puts the id in, not the shell and not the CLI.
    assert_eq!(
        seen[0].json()["query"],
        r#"pod_memory_working_set_bytes{quark_id="$job"}"#
    );

    let r = q.run(&[
        "metrics",
        "query",
        "up",
        "--service",
        "api",
        "--pipeline",
        "nightly",
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let seen = fake.requests("POST", "/metrics/query");
    assert_eq!(seen[1].param("service").as_deref(), Some("api"));
    assert_eq!(seen[1].param("pipeline").as_deref(), Some("nightly"));
    assert_eq!(seen[1].param("job"), None);
}

#[test]
fn a_failed_check_of_a_domain_says_what_to_look_at() {
    let fake = Fake::start();
    fake.ok(
        "POST",
        "/integrations/int-4kz7n2qf8m/check",
        json!({
            "id": "int-4kz7n2qf8m", "kind": "domain", "scope": "platform", "name": "main",
            "domain": "apps.example.com", "connector": true, "status": "error",
            "message": "No DNS record answers for names under apps.example.com.",
            "hostnames": 0, "created_at": "2026-01-01T00:00:00Z",
        }),
    );
    let q = Quark::new(&fake);
    let r = q.run(&["integration", "check", "int-4kz7n2qf8m", "--json"]);
    assert_eq!(r.code, exit::FAILED, "{}", r.stderr);
    assert_eq!(r.json()["kind"], "domain");
    let hint = r.error()["hint"].as_str().unwrap().to_string();
    assert!(hint.contains("wildcard"), "{hint}");
}

#[test]
fn a_picture_is_checked_here_and_sent_as_its_bytes() {
    let fake = Fake::start();
    fake.ok("GET", "/auth/me", me("ada", &["read", "write"]));
    let mut with_picture = support::user("ada");
    with_picture["avatar_url"] = json!("/api/v1/users/ada/avatar?v=0a1b2c3d4e5f6a7b");
    fake.ok("PUT", "/users/ada/avatar", with_picture);
    let q = Quark::new(&fake);
    // A WebP named .png: the kind comes from the bytes, not the name.
    let mut webp = b"RIFF\x40\0\0\0WEBPVP8 ".to_vec();
    webp.extend([7u8; 48]);
    std::fs::write(q.path("me.png"), &webp).unwrap();

    let r = q.run(&["user", "avatar", "set", "me.png"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.json()["avatar_url"],
        "/api/v1/users/ada/avatar?v=0a1b2c3d4e5f6a7b"
    );
    let r = q.run(&["user", "avatar", "set", "me.png", "-o", "table"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout
            .lines()
            .any(|l| l.starts_with("picture") && l.ends_with("yes")),
        "{}",
        r.stdout
    );
    let seen = fake.requests("PUT", "/users/ada/avatar");
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].body, webp);
    assert_eq!(seen[0].header("content-type"), Some("image/webp"));

    // Not a picture, or too large: refused before anything is sent.
    std::fs::write(
        q.path("notes.png"),
        b"<svg xmlns='http://www.w3.org/2000/svg'/>",
    )
    .unwrap();
    let r = q.run(&["user", "avatar", "set", "notes.png", "--user", "grace"]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    assert!(r.stderr.contains("not a PNG, JPEG or WebP"), "{}", r.stderr);
    let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
    big.resize(quark_model::AVATAR_MAX_BYTES + 1, 0);
    std::fs::write(q.path("big.png"), &big).unwrap();
    let r = q.run(&["user", "avatar", "set", "big.png"]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    assert!(r.stderr.contains("at most 512 KiB"), "{}", r.stderr);
    let r = q.run(&["user", "avatar", "set", "missing.png"]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    assert_eq!(fake.requests("PUT", "/users/ada/avatar").len(), 2);
    assert!(fake.requests("PUT", "/users/grace/avatar").is_empty());
}

#[test]
fn removing_a_picture_asks_first_and_can_name_someone() {
    let fake = Fake::start();
    fake.on("DELETE", "/users/grace/avatar", vec![Reply::empty(204)]);
    let q = Quark::new(&fake);
    let r = q.run(&["user", "avatar", "remove", "--user", "grace"]);
    assert_eq!(
        r.code,
        exit::USAGE,
        "no one to answer, so --yes is needed: {}",
        r.stderr
    );
    assert!(fake.requests("DELETE", "/users/grace/avatar").is_empty());
    let r = q.run(&[
        "user", "avatar", "rm", "--user", "grace", "--yes", "-o", "table",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "Removed grace's picture.\n");
    assert_eq!(fake.requests("DELETE", "/users/grace/avatar").len(), 1);
}

#[test]
fn urls_are_lines_through_a_pipe_unless_json_is_requested() {
    let fake = Fake::start();
    let mut svc = service("demo", "running");
    let urls = json!([{"url":"https://demo.example.com","public":false},{"url":"https://share.example.com","public":true}]);
    svc["urls"] = urls.clone();
    fake.ok("GET", "/services/demo", svc);
    fake.ok("GET", "/controls/demo", json!({"urls": urls}));
    fake.ok(
        "GET",
        "/dashboards/demo",
        json!({"url":"https://demo.example.com"}),
    );
    let q = Quark::new(&fake);
    for kind in ["dashboard", "control", "service"] {
        let plain = q.run(&[kind, "url", "demo"]);
        assert_eq!(plain.code, 0, "{}", plain.stderr);
        let (lines, doc) = if kind == "dashboard" {
            ("https://demo.example.com\n", urls[0]["url"].clone())
        } else {
            (
                "https://demo.example.com\nhttps://share.example.com\n",
                urls.clone(),
            )
        };
        assert_eq!(plain.stdout, lines);
        assert_eq!(q.run(&[kind, "url", "demo", "--json"]).json(), doc);
        assert_eq!(q.run(&[kind, "url", "demo", "-o", "json"]).json(), doc);
    }
}

#[test]
fn creation_warns_about_missing_gateway_addresses_in_both_formats() {
    let fake = Fake::start();
    let mut svc = service("demo", "running");
    svc["urls"] = json!([]);
    let control = json!({"id":"c-demo","owner":"ada","spec":{"name":"buttons","jobs":[JOB],"actions":["start"]},"urls":[],"created_at":"2026-01-05T09:00:00Z"});
    fake.ok("POST", "/services", svc.clone());
    fake.ok("POST", "/controls", control.clone());
    fake.ok("POST","/apply",json!({"jobs":[],"services":[svc],"dashboards":[],"controls":[control],"plan":{"jobs":[],"services":[],"max_cost":0,"service_rate":1,"ok":true}}));
    let q = Quark::new(&fake);
    let file = support::write(
        q.home.path(),
        "demo.yaml",
        "services:\n  - name: demo\n    image: ada/demo:1\n    port: 8080\n    resources: {cpu: '1', memory: 1Gi}\n",
    );
    for (args, n) in [
        (
            vec![
                "service",
                "create",
                "--name",
                "demo",
                "--image",
                "ada/demo:1",
                "--port",
                "8080",
                "--cpu",
                "1",
                "--memory",
                "1Gi",
            ],
            1,
        ),
        (
            vec![
                "control", "create", "--name", "buttons", "--job", JOB, "--action", "start",
            ],
            1,
        ),
        (vec!["apply", "-f", file.to_str().unwrap()], 2),
    ] {
        let r = q.run(&args);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(r.json()["warnings"].as_array().unwrap().len(), n);
        assert!(
            r.json()["warnings"][0]
                .as_str()
                .unwrap()
                .contains("expose.public")
        );
        let r = q.run(&[&args[..], &["-o", "table"]].concat());
        assert_eq!(r.stderr.matches("expose.public").count(), n, "{}", r.stderr);
    }
}

#[test]
fn comparison_prints_durations_in_the_shape_column() {
    let fake = Fake::start();
    fake.ok("POST", "/estimate", estimate(true, vec![]));
    let r = Quark::new(&fake).run(&[
        "job",
        "estimate",
        "--name",
        "train",
        "--image",
        "ada/train:1",
        "--cpu",
        "1",
        "--memory",
        "1Gi",
        "--compare",
        "max_runtime=45m",
        "-o",
        "table",
    ]);
    assert!(
        r.stdout.contains("max_runtime=45m"),
        "{} {}",
        r.stdout,
        r.stderr
    );
}

#[test]
fn dry_run_resolves_external_stages_and_prints_the_whole_plan() {
    let fake = Fake::start();
    fake.ok(
        "GET",
        "/pipelines/moons",
        json!({"jobs":[job(JOB,"train","succeeded")]}),
    );
    fake.ok("POST","/apply",json!({
        "jobs": [{"name":"evaluate","estimate":estimate(true,vec![])}],
        "services": [{"name":"report","estimate":estimate(true,vec![]),"urls":[{"public":true,"url":"https://report.example.com"}]}],
        "controls":[{"name":"buttons","action":"replace","urls":[]}],
        "dashboards":[{"name":"loss","action":"create"}],
        "missing_secrets":["demo-password"],
        "max_cost":1,"service_rate":1,"ok":false
    }));
    let q = Quark::new(&fake);
    let file = support::write(
        q.home.path(),
        "check.yaml",
        r#"
jobs:
  - name: evaluate
    image: ada/demo:1
    resources: {cpu: "1", memory: 1Gi}
    after: [moons/train]
controls:
  - name: buttons
    jobs: [moons/train, evaluate]
dashboards:
  - name: loss
    target: {job: moons/train}
    charts: [{title: Loss, query: loss}]
"#,
    );
    let r = q.run(&[
        "apply",
        "-f",
        file.to_str().unwrap(),
        "--dry-run",
        "-o",
        "table",
    ]);
    assert_eq!(r.code, exit::USAGE, "{}", r.stderr);
    // One row per service and page: what would be done, and where it would answer.
    let rows: Vec<Vec<&str>> = r
        .stdout
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    for row in [
        vec!["KIND", "NAME", "ACTION", "ADDRESS"],
        vec![
            "service",
            "report",
            "https://report.example.com",
            "(public)",
        ],
        vec!["dashboard", "loss", "create"],
        vec!["control", "buttons", "replace", "none"],
        vec!["Missing", "secrets"],
        vec!["-", "demo-password"],
    ] {
        assert!(rows.contains(&row), "{row:?} in\n{}", r.stdout);
    }
    let body = fake.requests("POST", "/apply")[0].json();
    assert_eq!(body["jobs"][0]["after"], json!([JOB]));
    assert_eq!(body["controls"][0]["jobs"], json!([JOB, "evaluate"]));
    assert_eq!(body["dashboards"][0]["target"]["job"], JOB);
}
