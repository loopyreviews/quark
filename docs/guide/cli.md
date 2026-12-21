# The CLI

`quark` is the command people and coding agents use to work with Quark. Everything the dashboard
does, it does too, and it is built to be scripted: JSON on a pipe, exit codes that say what went
wrong, dry runs, and retries that cannot create anything twice. The
[CLI reference](../cli.md) lists every command and flag.

## Install and sign in

The [quickstart](getting-started.md) installs the command and signs in. In short:

```sh
cargo install --locked --git https://github.com/loopyreviews/quark quark-cli
quark auth login --server https://quark.example.com
quark doctor
```

`quark doctor` checks the configuration, the server, your token, the clock, that the command and
the server are versions that work together, and the registry login.

## Contexts

A context is a server and a token. `quark auth login` saves one, in a file only you can read, and
makes it the current one. Several servers are several contexts:

```sh
quark auth login --server https://quark.staging.example.com --name staging
quark context list
quark context use staging
quark job list --context default        # one command against another context
```

Variables win over the context for one command: `QUARK_SERVER`, `QUARK_TOKEN` (or
`QUARK_TOKEN_FILE`) and `QUARK_CONTEXT`. A context's token is never sent to a different
`QUARK_SERVER`. In CI, sign in with a token made in the dashboard:

```sh
printf '%s' "$QUARK_TOKEN" | quark auth login --server https://quark.example.com --token-stdin
```

Tokens, passwords and secret values are never read from the command line: they come from stdin,
a file, or a named environment variable. `quark explain environment` lists every variable.

## Output

On a terminal, commands print tables. Anywhere else (a pipe, a script, a coding agent), stdout
carries exactly the API's JSON and nothing else, and notes and progress go to stderr.

| flag | prints |
|---|---|
| `-o table` | aligned columns for people; the default on a terminal |
| `-o json`, `--json` | the API's JSON, unchanged; the default off a terminal |
| `-o yaml` | the same document as YAML |
| `-o name` | ids only, one per line |

```sh
quark whoami --json | jq -r .user.username
quark job list -o name
```

Two exceptions keep scripts short. `quark service url`, `quark control url` and
`quark dashboard url` print plain addresses, one per line, wherever they run; ask for `--json`
to get the API's shape. And a create or apply that leaves a service or a control page without an
address adds a `warnings` array to its result.

The JSON is a compatibility promise: its shapes are the [API's](../api.md). Off a terminal, list
commands page through everything; `--limit` caps them.

## Exit codes

Every command exits with a code that says what kind of thing went wrong, and with JSON output
stderr carries one line, `{"error": {"code": ..., "message": ..., "hint": ..., "retryable": ...}}`.

| code | means |
|---|---|
| `0` | It worked. For `submit`, the job was accepted, which is not the job succeeding. |
| `1` | The thing asked about failed: a waited-on job ended badly, a check failed. |
| `2` | The command line or a spec is wrong. Fix the input; retrying will not help. |
| `3` | Not allowed by your role or policy. |
| `4` | The server could not be reached or failed. Retry later; for a write, look before repeating it. |
| `5` | Not signed in, or the token expired. Run `quark auth login`. |
| `6` | No such job, service, user or other thing. |
| `7` | It clashes with the current state. Fetch it and decide again. |
| `8` | A compute-unit limit, a quota or a rate limit. |
| `9` | A wait reached `--timeout`. Nothing was cancelled. |
| `10` | This server runs without the part that was asked for: the registry, metrics, dashboards, integrations or control pages. |
| `130` | Interrupted. Nothing was cancelled. |

`retryable: true` means the same request may succeed later unchanged; the command has already
retried it a few times before giving up.

## Safe to retry, safe to try

- **Dry runs.** `--dry-run` on `submit`, `create`, `update`, `scale`, `apply`, `retry` and
  `policy set` shows what would happen, with the estimate or the plan, and changes nothing.
- **Idempotency.** Every command that creates something sends an `Idempotency-Key` and reuses it
  across its own retries, so a retry never creates twice. Pass `--idempotency-key` with a stable
  value when you might run the whole command again, for example after exit 4.
- **Waiting.** `quark job wait`, `quark pipeline wait` and `--wait` on submit, create and apply
  wait for the outcome; `--timeout` bounds them.
- **Confirmations.** Destructive commands ask on a terminal. Without one they need `--yes`.

```sh
quark apply -f nightly.yaml --dry-run
quark job submit -f train.yaml --idempotency-key train-2026-12-21
quark job wait train --timeout 3h
```

## Reference built in

`quark explain` prints reference text that ships with the command, so an agent never has to
guess a field:

| topic | what |
|---|---|
| `job-spec` | every field of a job spec, and the flag that sets it |
| `service-spec` | every field of a service spec, access modes and lifetimes |
| `manifest` | manifests for `quark apply`: pipelines of jobs, services, dashboards and controls |
| `compute-units` | how compute units are charged and reserved, and how to read an estimate |
| `queue` | job states, why a job waits or failed, and what to do about each |
| `exit-codes` | exit codes, the error document, and which errors to retry |
| `environment` | variables, contexts and the configuration file |
| `output` | output formats, waiting, retries and idempotency |
| `policy` | roles, permissions and limits, and the platform settings |
| `images` | pushing images without Docker, references, platforms and retention |
| `dashboards` | metrics, the labels Quark adds, queries and dashboards |
| `workflows` | worked examples, from an image to a finished job |

Every command also takes `--help`, with examples.

The server's own docs are there for agents too: `/docs/llms.txt` lists every page,
`/docs/llms-full.txt` is all of them in one file, and any page comes back as Markdown when asked
for with `Accept: text/markdown`.

## More

```sh
quark api GET /queue                      # any API route, signed in, like gh api
quark events --topic jobs                 # the change stream, one JSON object per line
quark completion zsh > "${fpath[1]}/_quark"
```

`--agent NAME` (or `QUARK_AGENT`) names the coding agent running a command for the audit log;
Claude Code, Codex and Muse are detected on their own. `quark skills install` teaches them to use
the command: see [agent skills](../../skills/README.md).

## Read next

- [CLI reference](../cli.md)
- `quark --help`, `quark explain`
