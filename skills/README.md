# Agent skills

Skills teach coding agents (Claude Code, Codex, Muse) how to work with Quark. The `quark`
binary carries every skill in this directory, embedded at build time, and installs them with
`quark skills install`.

## Layout

One directory per skill. The directory name is the name the skill is installed under.

```
skills/
  README.md            this file; top-level files are not shipped
  quark/
    SKILL.md           required: front matter, then the instructions
    reference/
      jobs.md          any other files the skill refers to
```

`SKILL.md` starts with YAML front matter that names the skill and says when to use it:

```markdown
---
name: quark
description: Run jobs and services on Quark, read what they cost, and push images. Use when the user asks to train, run, serve or schedule work on the cluster.
---

# Quark

...
```

`name` and `description` are required by the agents; `quark skills list` shows them. A
directory without a `SKILL.md` is not a skill and is not shipped. Hidden files (names starting
with `.`) are left out.

## Building

`crates/quark-cli/build.rs` walks this directory and embeds every file, so editing a skill
rebuilds the binary. An empty directory is fine: the binary then ships no skills, and
`quark skills install` says so.

## Where skills are installed

| Agent | User scope (default) | Project scope (`--scope project`) |
|---|---|---|
| Claude Code | `$CLAUDE_CONFIG_DIR/skills`, or `~/.claude/skills` | `.claude/skills` |
| Codex | `$CODEX_HOME/skills`, or `~/.codex/skills` | `.codex/skills` |
| Muse | `$XDG_CONFIG_HOME/muse/skills`, or `~/.config/muse/skills` | `.muse/skills` |

`quark skills install` with no agent named installs for the agents found on the machine (their
home directory exists or their command is on `PATH`). It records a digest of every copy it
writes, so running it again replaces only its own unedited copies and keeps a copy someone
edited unless `--force` is given. `quark skills uninstall` removes what it installed on the
same terms.

## Writing a skill

- Say what the agent should do, in the order it should do it, with commands that work as written.
- Prefer `--json` and exit codes in instructions for agents: `quark explain exit-codes` and
  `quark explain output` describe both.
- Point at `quark explain <topic>` and `--help` rather than copying reference text, so a skill
  does not go stale when the command changes.
- Use invented names (`ada`, `grace`, `linus`) and `example.com` in examples. This repository is
  public: no real hostnames, addresses or tokens.
