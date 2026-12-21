//! `quark skills` against a temporary home: what ships, where each agent keeps skills, and
//! installing without trampling a person's edits.

mod support;

use quark_model::exit;
use serde_json::Value;
use support::Quark;

fn shipped(q: &Quark) -> Vec<String> {
    let r = q.run(&["skills", "list", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    r.json()["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect()
}

fn actions(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["action"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn list_shows_each_agents_directory() {
    let mut q = Quark::bare();
    q.set(
        "CODEX_HOME",
        &q.home.path().join("codex-home").to_string_lossy(),
    );
    let r = q.run(&["skills", "list", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let v = r.json();
    let skills = v["skills"].as_array().unwrap().len();
    let installs = v["installs"].as_array().unwrap();
    assert_eq!(installs.len(), skills * 3, "one row per skill and agent");
    let home = q.home.path().to_string_lossy().to_string();
    for i in installs {
        assert_eq!(i["state"], "absent");
        let path = i["path"].as_str().unwrap();
        match i["agent"].as_str().unwrap() {
            "claude" => assert!(path.starts_with(&format!("{home}/.claude/skills/"))),
            "codex" => assert!(path.starts_with(&format!("{home}/codex-home/skills/"))),
            "muse" => assert!(path.starts_with(&format!("{home}/.config/muse/skills/"))),
            other => panic!("unexpected agent {other}"),
        }
    }
}

#[test]
fn install_is_idempotent_and_keeps_edits() {
    let q = Quark::bare();
    let names = shipped(&q);
    let r = q.run(&["skills", "install", "claude"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let first = r.json();
    if names.is_empty() {
        // This build carries no skills: installing does nothing, says so, and succeeds.
        assert!(actions(&first).is_empty());
        assert!(r.stderr.contains("no skills"), "{}", r.stderr);
        return;
    }
    assert!(actions(&first).iter().all(|a| a == "installed"), "{first}");
    let dir = q.home.path().join(".claude/skills");
    let skill_md = dir.join(&names[0]).join("SKILL.md");
    assert!(skill_md.exists());

    let again = q.run(&["skills", "install", "claude"]).json();
    assert!(actions(&again).iter().all(|a| a == "unchanged"), "{again}");

    std::fs::write(&skill_md, "my own notes").unwrap();
    let r = q.run(&["skills", "install", "claude"]);
    assert!(actions(&r.json()).contains(&"kept".to_string()));
    assert_eq!(std::fs::read_to_string(&skill_md).unwrap(), "my own notes");
    assert!(r.stderr.contains("--force"), "{}", r.stderr);

    let forced = q.run(&["skills", "install", "claude", "--force"]).json();
    assert!(actions(&forced).contains(&"replaced".to_string()));
    assert_ne!(std::fs::read_to_string(&skill_md).unwrap(), "my own notes");

    let dry = q
        .run(&["skills", "uninstall", "claude", "--dry-run"])
        .json();
    assert!(actions(&dry).iter().all(|a| a == "removed"));
    assert!(skill_md.exists(), "a dry run changes nothing");
    let gone = q.run(&["skills", "uninstall", "claude"]).json();
    assert!(actions(&gone).iter().all(|a| a == "removed"));
    assert!(!dir.join(&names[0]).exists());
}

#[test]
fn project_scope_and_unknown_agents() {
    let q = Quark::bare();
    let project = q.home.path().join("work");
    std::fs::create_dir_all(&project).unwrap();
    let r = q.run(&[
        "skills",
        "install",
        "codex",
        "--scope",
        "project",
        "--project-dir",
        project.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    for item in r.json()["items"].as_array().unwrap() {
        assert!(
            item["path"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{}/.codex/skills/", project.display()))
        );
        assert_eq!(item["scope"], "project");
    }
    assert_eq!(q.run(&["skills", "install", "vim"]).code, exit::USAGE);
    // With no agent named and none on this machine, there is nothing to guess.
    let none = q.run(&["skills", "install"]);
    assert_eq!(none.code, exit::USAGE, "{}", none.stderr);
    assert!(
        none.error()["hint"]
            .as_str()
            .unwrap()
            .contains("quark skills install claude")
    );
    // An agent's home directory is enough to find it.
    std::fs::create_dir_all(q.home.path().join(".claude")).unwrap();
    let found = q.run(&["skills", "install", "--dry-run"]);
    assert_eq!(found.code, 0, "{}", found.stderr);
    assert!(
        found.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["agent"] == "claude")
    );
}

#[test]
fn show_prints_a_shipped_file() {
    let q = Quark::bare();
    let names = shipped(&q);
    let missing = q.run(&["skills", "show", "no-such-skill"]);
    assert_eq!(missing.code, exit::NOT_FOUND);
    if let Some(name) = names.first() {
        let r = q.run(&["skills", "show", name]);
        assert_eq!(r.code, 0);
        assert!(
            r.stdout.starts_with("---"),
            "SKILL.md starts with its front matter"
        );
        assert_eq!(
            q.run(&["skills", "show", name, "no-such-file.md"]).code,
            exit::NOT_FOUND
        );
    }
}
