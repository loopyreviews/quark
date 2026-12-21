//! Which coding agent runs the command, for the `X-Quark-Agent` header.
//!
//! The answer is attribution only: it lands in the audit log and grants nothing. `--agent` or
//! `QUARK_AGENT` name it outright; otherwise the variables each agent sets for the commands it
//! runs give it away. Variables a person exports for an agent (`CODEX_HOME`, API keys) do not
//! count, because they would mislabel a plain terminal.

use std::collections::HashMap;

/// The agents the command knows by name and can install skills into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Muse,
}

impl AgentKind {
    pub const ALL: [AgentKind; 3] = [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Muse];

    /// The short id used on the command line and in the header.
    pub fn id(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Muse => "muse",
        }
    }

    pub fn display(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Muse => "Muse",
        }
    }

    /// The executable on `PATH`, used to tell whether the agent is installed.
    pub fn executable(self) -> &'static str {
        self.id()
    }

    /// Accepts the common spellings: `claude`, `claude-code`, `Claude Code`, `openai-codex`.
    pub fn from_id(id: &str) -> Option<AgentKind> {
        match id
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '_'], "-")
            .as_str()
        {
            "claude" | "claude-code" | "claudecode" => Some(AgentKind::ClaudeCode),
            "codex" | "openai-codex" => Some(AgentKind::Codex),
            "muse" | "meta-muse" => Some(AgentKind::Muse),
            _ => None,
        }
    }

    fn markers(self) -> &'static [&'static str] {
        match self {
            AgentKind::ClaudeCode => &["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT"],
            AgentKind::Codex => &[
                "CODEX_THREAD_ID",
                "CODEX_SANDBOX",
                "CODEX_SANDBOX_NETWORK_DISABLED",
                "CODEX_SESSION_ID",
            ],
            AgentKind::Muse => &[
                "MUSE_CURRENT_SESSION_LOG",
                "MUSE_SESSION_ID",
                "MUSE_SESSIONS",
            ],
        }
    }
}

/// Other agents recognised by their environment, for attribution only (no skill install).
const OTHER_MARKERS: &[(&str, &[&str])] = &[
    ("cursor", &["CURSOR_AGENT", "CURSOR_TRACE_ID"]),
    ("gemini", &["GEMINI_CLI"]),
    ("aider", &["AIDER_MODEL", "AIDER_CHAT_HISTORY_FILE"]),
];

/// The agent's name for the header, or `None` for a person at a terminal.
///
/// `explicit` is `--agent`, then `QUARK_AGENT`. A known agent's name is normalised; any other
/// name is kept, cleaned of control characters and cut to 40 characters.
pub fn identify(explicit: Option<&str>, env: &HashMap<String, String>) -> Option<String> {
    let named = explicit
        .map(str::to_string)
        .or_else(|| env.get("QUARK_AGENT").cloned())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(name) = named {
        return Some(match AgentKind::from_id(&name) {
            Some(kind) => kind.id().to_string(),
            None => name
                .chars()
                .filter(|c| !c.is_control())
                .take(40)
                .collect::<String>()
                .to_ascii_lowercase(),
        });
    }
    let set = |k: &str| env.get(k).is_some_and(|v| !v.is_empty());
    for kind in AgentKind::ALL {
        if kind.markers().iter().any(|m| set(m)) {
            return Some(kind.id().to_string());
        }
    }
    for (id, markers) in OTHER_MARKERS {
        if markers.iter().any(|m| set(m)) {
            return Some((*id).to_string());
        }
    }
    None
}

/// [`identify`] over the process environment.
pub fn detect(explicit: Option<&str>) -> Option<String> {
    let env: HashMap<String, String> = std::env::vars().collect();
    identify(explicit, &env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn explicit_names_win_and_normalise() {
        let e = env(&[("CLAUDECODE", "1")]);
        assert_eq!(identify(Some("codex"), &e).as_deref(), Some("codex"));
        assert_eq!(identify(Some("Claude Code"), &e).as_deref(), Some("claude"));
        assert_eq!(identify(Some("MyBot"), &e).as_deref(), Some("mybot"));
        assert_eq!(identify(Some("  "), &e).as_deref(), Some("claude"));
        assert_eq!(
            identify(None, &env(&[("QUARK_AGENT", "openai-codex")])).as_deref(),
            Some("codex")
        );
    }

    #[test]
    fn detects_agents_from_their_variables() {
        assert_eq!(
            identify(None, &env(&[("CLAUDECODE", "1")])).as_deref(),
            Some("claude")
        );
        assert_eq!(
            identify(None, &env(&[("CODEX_SANDBOX", "seatbelt")])).as_deref(),
            Some("codex")
        );
        assert_eq!(
            identify(None, &env(&[("MUSE_SESSION_ID", "x")])).as_deref(),
            Some("muse")
        );
        assert_eq!(
            identify(None, &env(&[("CURSOR_AGENT", "1")])).as_deref(),
            Some("cursor")
        );
    }

    #[test]
    fn exported_settings_are_not_an_agent() {
        let e = env(&[
            ("CODEX_HOME", "/x"),
            ("ANTHROPIC_API_KEY", "k"),
            ("CLAUDECODE", ""),
        ]);
        assert_eq!(identify(None, &e), None);
    }
}
