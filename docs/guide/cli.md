# The CLI

`quark` is the command people and coding agents use to work with Quark. Everything the dashboard
does, it does too, and it is built to be scripted: JSON on a pipe, exit codes that say what went
wrong, dry runs, and retries that cannot create anything twice. The
[CLI reference](../cli.md) lists every command and flag.

## Install and sign in

The [quickstart](getting-started.md) installs the command and signs in. In short:

```sh
brew install breezyindustries/quark/quark
quark auth login --server https://quark.example.com
quark doctor
```

The quickstart has the other ways to install it: from a release, from source, or out of the
server's image. `quark doctor` checks the configuration, the server, your token, the clock, that
the command and the server are versions that work together, and the registry login, and says when
a newer release of the command is out. The command [updates itself](#updating).

## Profiles

A profile is a server and the token for it. `quark auth login` saves one for each server you sign
in to, in a file only you can read, names it after the server's host
(`https://quark.example.com` becomes `example`) and makes it the current profile: the one
commands use. `quark auth status` shows the server, the profile and the user you are on.

Variables win over the profile for one command: `QUARK_SERVER` and `QUARK_TOKEN` (or
`QUARK_TOKEN_FILE`). A profile's token is never sent to a different `QUARK_SERVER`. In CI, sign in
with a token made in the dashboard:

```sh
printf '%s' "$QUARK_TOKEN" | quark auth login --server https://quark.example.com --token-stdin
```

Tokens, passwords and secret values are never read from the command line: they come from stdin,
a file, or a named environment variable. `quark explain environment` lists every variable.

## More than one server

Signing in to a second server adds a second profile and leaves the first one signed in:

```sh
quark auth login --server https://quark.staging.example.com   # a new profile, staging, now current
quark profile list
quark profile use example               # back to the first server
quark job list --profile staging        # one command against another profile
```

The sign-in says where it went, and the list marks the profile in use:

```text
Signed in as ada on https://quark.staging.example.com (new profile staging, now current).

    NAME      SERVER                              USER   SIGNED IN
    example   https://quark.example.com           ada    yes
*   staging   https://quark.staging.example.com   ada    yes
```

A command uses the profile named by `--profile`, else by `QUARK_PROFILE`, else the current one.
Set `QUARK_PROFILE` to keep one shell on one server while another works elsewhere.

- **Names.** A new profile is named after the first part of the host that tells servers apart:
  `quark.staging.example.com` is `staging`, `localhost:8080` is `localhost`, and a name that is
  taken gets `-2`. Choose your own with `quark auth login --profile work`, or change it later
  with `quark profile rename staging lab`.
- **Signing in again.** A server you have signed in to before keeps its profile, whichever is
  current. Only `--profile` with the name of an existing profile replaces a sign-in. For two
  accounts on one server, give the second its own name.
- **In a prompt or a script.** `quark profile current` prints the name of the profile in use and
  nothing else.
- **Leaving.** `quark auth logout` revokes the token and keeps the profile; `quark profile remove`
  forgets the server too. Removing the current profile leaves none current, rather than moving
  you to another server: choose one with `quark profile use`.

```sh
quark auth login --server https://quark.example.com --profile admin   # a second account
quark profile rename staging lab
quark profile current
quark profile remove lab
```

> [!NOTE]
> A profile was called a context before 0.2. `quark context`, `--context` and `QUARK_CONTEXT`
> still work, the configuration file is unchanged, and JSON that had a `context` field still has
> it next to `profile`.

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
| `environment` | variables, profiles and the configuration file |
| `output` | output formats, waiting, retries and idempotency |
| `policy` | roles, permissions and limits, and the platform settings |
| `images` | pushing images without Docker, references, platforms and retention |
| `dashboards` | metrics, the labels Quark adds, queries and dashboards |
| `workflows` | worked examples, from an image to a finished job |

Every command also takes `--help`, with examples.

The server's own docs are there for agents too: `/docs/llms.txt` lists every page,
`/docs/llms-full.txt` is all of them in one file, and any page comes back as Markdown when asked
for with `Accept: text/markdown`.

## Updating

A copy installed with Homebrew or from a release keeps itself up to date. At most once a day, a
command starts a check in the background, which reads the feed of the newest release and
installs it when it is newer than this copy. The check never delays the command that started it
and never prints into its output. After an update, the next command on a terminal says so once,
on stderr:

```text
quark updated itself: 0.2.0 -> 0.2.1.
```

To look, to update now, or to stop the automatic updates:

```sh
quark update --check      # this version, the newest, and how this copy is updated
quark update              # update now
quark update --auto off   # only update when asked; --auto on turns it back on
```

How a copy is updated depends on how it was installed, which `quark update --check` shows:

| this copy | `quark update` |
|---|---|
| installed with Homebrew | runs `brew update`, then `brew upgrade breezyindustries/quark/quark`, or the same formula in the tap this copy came from |
| a release's executable, in a directory you can write to | downloads the release for this system, checks its size and SHA-256 against what the release names, and puts it in place of the old one in one step |
| a release's executable, anywhere else | changes nothing, and prints the command that replaces it |
| built from source, with `cargo install` or in a build directory | changes nothing, and says how to build the new version |

Only the first two update by themselves. Automatic updates are also off when `QUARK_NO_UPDATE`
or `CI` is set, after `quark update --auto off`, and for a Homebrew copy when Homebrew's own
`HOMEBREW_NO_AUTO_UPDATE` is set. `quark update` works by hand in every one of these cases, and
`quark version` and `quark doctor` say when a newer release is known.

Nothing is installed that is not what the release names: a download of another size or with
another SHA-256 is refused and the copy you have stays. A release is never replaced by an older
one. The checks guard against a damaged or swapped download; they are not a signature.

Behind a mirror of the releases, set `QUARK_UPDATE_FEED` to the address of its `latest.json`.

> [!NOTE]
> An update moves the command to the newest release, whatever version your server runs.
> `quark doctor` warns when the command and the server differ in more than the patch version. To
> stay on the version of a server that is upgraded later, turn automatic updates off.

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
