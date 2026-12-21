//! The agent skills built into the binary, and installing them into coding agents.
//!
//! Each skill is a directory with a `SKILL.md` whose front matter has `name` and `description`.
//! The files are embedded at build time from the repository's `skills/` directory.
//!
//! Installing is careful with what is already there. The command records a digest of every copy
//! it writes (in `<config dir>/skills.json`), so it can tell its own unedited copy (replaced when
//! the shipped skill changes) from one a person edited or wrote themselves (kept unless
//! `--force`). New copies are written beside the old one and renamed into place, so an agent
//! never sees half a skill.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent::AgentKind;
use crate::cli::SkillScope;
use crate::config::{config_dir, write_private};
use crate::error::{CliError, Result, io_error};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/skills.rs"));
}

/// One shipped skill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    /// The directory name, which is also how it is installed.
    pub dir: String,
    /// `name` from the front matter, or the directory name.
    pub name: String,
    pub description: String,
    /// Files relative to the skill's directory, sorted, with their contents.
    pub files: Vec<(String, &'static [u8])>,
}

impl Skill {
    /// The digest of the shipped files, comparable with [`tree_digest`] of an installed copy.
    pub fn digest(&self) -> String {
        digest_files(self.files.iter().map(|(p, b)| (p.clone(), b.to_vec())))
    }
}

/// The skills this binary carries.
pub fn shipped() -> Vec<Skill> {
    from_files(embedded::SKILL_FILES)
}

/// Groups `(skills-relative path, bytes)` into skills. Directories without a `SKILL.md` are not
/// skills and are left out.
pub fn from_files(files: &[(&str, &'static [u8])]) -> Vec<Skill> {
    let mut by_dir: BTreeMap<String, Vec<(String, &'static [u8])>> = BTreeMap::new();
    for (rel, bytes) in files {
        if let Some((dir, rest)) = rel.split_once('/') {
            by_dir
                .entry(dir.to_string())
                .or_default()
                .push((rest.to_string(), *bytes));
        }
    }
    let mut out = Vec::new();
    for (dir, mut files) in by_dir {
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let Some((_, md)) = files.iter().find(|(p, _)| p == "SKILL.md") else {
            continue;
        };
        let (name, description) = front_matter(&String::from_utf8_lossy(md));
        out.push(Skill {
            name: name.unwrap_or_else(|| dir.clone()),
            description: description.unwrap_or_default(),
            dir,
            files,
        });
    }
    out
}

/// Reads `name` and `description` from YAML front matter (`---` lines around `key: value`).
pub fn front_matter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut block = String::new();
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        block.push_str(line);
        block.push('\n');
    }
    let Ok(serde_yaml::Value::Mapping(m)) = serde_yaml::from_str::<serde_yaml::Value>(&block)
    else {
        return (None, None);
    };
    let get = |k: &str| {
        m.get(serde_yaml::Value::String(k.into()))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
    };
    (get("name"), get("description"))
}

fn digest_files(files: impl Iterator<Item = (String, Vec<u8>)>) -> String {
    let mut sorted: Vec<(String, Vec<u8>)> = files.collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    for (path, bytes) in sorted {
        h.update(path.as_bytes());
        h.update([0]);
        h.update((bytes.len() as u64).to_be_bytes());
        h.update(&bytes);
    }
    format!("sha256:{}", hex::encode(h.finalize()))
}

/// The digest of a directory tree as installed, or `None` if it does not exist. Hidden files
/// (editor swap files, `.DS_Store`) are ignored so they do not make a copy look edited.
pub fn tree_digest(dir: &Path) -> Result<Option<String>> {
    if !dir.exists() {
        return Ok(None);
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    Ok(Some(digest_files(files.into_iter())))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| io_error("read", dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_error("read", dir, e))?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let kind = entry.file_type().map_err(|e| io_error("read", &path, e))?;
        if kind.is_dir() {
            walk(root, &path, out)?;
        } else if kind.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("/");
            let bytes = std::fs::read(&path).map_err(|e| io_error("read", &path, e))?;
            out.push((rel, bytes));
        }
    }
    Ok(())
}

/// Where an agent keeps skills, at a scope.
pub fn skills_dir(agent: AgentKind, scope: SkillScope, project: &Path) -> Result<PathBuf> {
    if scope == SkillScope::Project {
        return Ok(project.join(match agent {
            AgentKind::ClaudeCode => ".claude/skills",
            AgentKind::Codex => ".codex/skills",
            AgentKind::Muse => ".muse/skills",
        }));
    }
    let home = home()?;
    let env_dir = |var: &str| {
        std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    Ok(match agent {
        AgentKind::ClaudeCode => env_dir("CLAUDE_CONFIG_DIR")
            .unwrap_or_else(|| home.join(".claude"))
            .join("skills"),
        AgentKind::Codex => env_dir("CODEX_HOME")
            .unwrap_or_else(|| home.join(".codex"))
            .join("skills"),
        AgentKind::Muse => env_dir("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("muse")
            .join("skills"),
    })
}

fn home() -> Result<PathBuf> {
    dirs::home_dir()
        .ok_or_else(|| CliError::local("Could not find your home directory.").hint("Set HOME."))
}

/// The agents present on this machine: their home directory exists or their executable is on
/// `PATH`.
pub fn detect_agents() -> Vec<AgentKind> {
    let Ok(home) = home() else { return Vec::new() };
    AgentKind::ALL
        .into_iter()
        .filter(|a| {
            let marker = match a {
                AgentKind::ClaudeCode => std::env::var_os("CLAUDE_CONFIG_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".claude")),
                AgentKind::Codex => std::env::var_os("CODEX_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".codex")),
                AgentKind::Muse => std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"))
                    .join("muse"),
            };
            marker.is_dir() || on_path(a.executable())
        })
        .collect()
}

fn on_path(exe: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|d| {
        let p = d.join(exe);
        p.is_file()
    })
}

/// Turns agent arguments into agents, or detects them when none were given.
pub fn agents(given: &[String]) -> Result<Vec<AgentKind>> {
    if given.is_empty() {
        let found = detect_agents();
        if found.is_empty() {
            return Err(CliError::usage("No coding agent was found on this machine (looked for Claude Code, Codex and Muse).")
                .hint("Name the agents to install for, like quark skills install claude codex."));
        }
        return Ok(found);
    }
    let mut out = BTreeSet::new();
    for g in given {
        if g == "all" {
            out.extend(AgentKind::ALL);
            continue;
        }
        out.insert(AgentKind::from_id(g).ok_or_else(|| {
            CliError::usage(format!("\"{g}\" is not an agent this command installs skills for; use claude, codex, muse or all."))
        })?);
    }
    Ok(out.into_iter().collect())
}

/// Copies this command wrote: install path to the digest it wrote.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Records {
    #[serde(default)]
    pub installed: BTreeMap<String, String>,
}

impl Records {
    fn path() -> Result<PathBuf> {
        Ok(config_dir()?.join("skills.json"))
    }

    pub fn load() -> Result<Records> {
        let path = Records::path()?;
        match std::fs::read(&path) {
            Ok(b) => Ok(serde_json::from_slice(&b).unwrap_or_default()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Records::default()),
            Err(e) => Err(io_error("read", &path, e)),
        }
    }

    pub fn save(&self) -> Result<()> {
        let body = serde_json::to_vec_pretty(self)
            .map_err(|e| CliError::local(format!("Could not encode the skill records: {e}.")))?;
        write_private(&Records::path()?, &body)
    }
}

/// What is at a skill's install path, compared with the shipped skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Not installed.
    Absent,
    /// The same as the shipped skill.
    Current,
    /// An older copy this command wrote and nobody edited.
    Outdated,
    /// Edited since it was installed, or not written by this command.
    Modified,
}

pub fn state(skill: &Skill, dest: &Path, records: &Records) -> Result<State> {
    let Some(have) = tree_digest(dest)? else {
        return Ok(State::Absent);
    };
    if have == skill.digest() {
        return Ok(State::Current);
    }
    match records.installed.get(&dest.to_string_lossy().to_string()) {
        Some(wrote) if *wrote == have => Ok(State::Outdated),
        _ => Ok(State::Modified),
    }
}

/// Writes a skill to `dest`: a staging directory beside it, then a rename.
pub fn write_skill(skill: &Skill, dest: &Path) -> Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| CliError::local(format!("{} has no parent directory.", dest.display())))?;
    std::fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
    let staging = tempfile::Builder::new()
        .prefix(&format!(".{}-staging-", skill.dir))
        .tempdir_in(parent)
        .map_err(|e| io_error("create a staging directory in", parent, e))?;
    for (rel, bytes) in &skill.files {
        let path = staging.path().join(rel);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io_error("create", dir, e))?;
        }
        std::fs::write(&path, bytes).map_err(|e| io_error("write", &path, e))?;
    }
    let staged = staging.keep();
    if dest.exists() {
        let old = parent.join(format!(".{}-old-{}", skill.dir, std::process::id()));
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(dest, &old).map_err(|e| io_error("move aside", dest, e))?;
        if let Err(e) = std::fs::rename(&staged, dest) {
            // Put the old copy back so a failure leaves what was there.
            let _ = std::fs::rename(&old, dest);
            let _ = std::fs::remove_dir_all(&staged);
            return Err(io_error("install", dest, e));
        }
        let _ = std::fs::remove_dir_all(&old);
    } else if let Err(e) = std::fs::rename(&staged, dest) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(io_error("install", dest, e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static FILES: &[(&str, &[u8])] = &[
        (
            "quark/SKILL.md",
            b"---\nname: quark\ndescription: Run work on Quark.\n---\n# Quark\n",
        ),
        ("quark/reference/jobs.md", b"jobs"),
        ("notes/README.txt", b"no skill here"),
    ];

    #[test]
    fn groups_files_and_reads_front_matter() {
        let s = from_files(FILES);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "quark");
        assert_eq!(s[0].description, "Run work on Quark.");
        assert_eq!(s[0].files.len(), 2);
        assert_eq!(front_matter("# no front matter"), (None, None));
    }

    #[test]
    fn states_and_atomic_writes() {
        let skill = from_files(FILES).remove(0);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("skills").join("quark");
        let mut records = Records::default();
        assert_eq!(state(&skill, &dest, &records).unwrap(), State::Absent);
        write_skill(&skill, &dest).unwrap();
        assert_eq!(state(&skill, &dest, &records).unwrap(), State::Current);
        assert_eq!(tree_digest(&dest).unwrap().unwrap(), skill.digest());

        // An edited copy is not ours any more.
        std::fs::write(dest.join("SKILL.md"), "mine").unwrap();
        assert_eq!(state(&skill, &dest, &records).unwrap(), State::Modified);
        // Unless the records say we wrote exactly that.
        records.installed.insert(
            dest.to_string_lossy().to_string(),
            tree_digest(&dest).unwrap().unwrap(),
        );
        assert_eq!(state(&skill, &dest, &records).unwrap(), State::Outdated);

        write_skill(&skill, &dest).unwrap();
        assert_eq!(state(&skill, &dest, &records).unwrap(), State::Current);
        let leftovers: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(leftovers, vec!["quark".to_string()]);
    }

    #[test]
    fn agent_names() {
        assert_eq!(
            agents(&["claude".into(), "codex".into()]).unwrap(),
            vec![AgentKind::ClaudeCode, AgentKind::Codex]
        );
        assert_eq!(agents(&["all".into()]).unwrap().len(), 3);
        assert!(agents(&["vim".into()]).is_err());
    }
}
