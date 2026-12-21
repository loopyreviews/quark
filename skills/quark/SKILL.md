---
name: quark
description: Run work on a Quark cluster with the `quark` command. Use it whenever someone asks to train a model, run, queue or schedule a job or a pipeline, serve, deploy, expose or share a service or a demo, set up a metrics dashboard or a control page, push an image, or asks about compute units (CU), quota, limits, GPUs, nodes or the queue on Quark. Start here; it says which quark-* skill to read for the task.
---

# Quark

Quark runs jobs (work that finishes) and services (work that answers HTTP) on a shared
Kubernetes cluster. Every job waits in a priority queue and every workload is charged in compute
units (CU) for the resources it holds, against the person's weekly and monthly limits. You drive
all of it with the `quark` command; never use `kubectl` against a Quark cluster.

## Check the setup first

```sh
quark doctor --json    # config, server, token, clock: {"ok": true, "checks": [...]}
quark version --json   # what this server offers: .server.features, .server.gateway, .server.registry
quark whoami --json    # .user.username, .user.policy (limits), .usage.week / .month
```

- `quark doctor` exits with the code of its first failure; each failed check has a `hint`.
- Exit 5 means not signed in. If `quark context list --json` is empty, ask the person for the
  server's address once, then run `quark auth login --server https://quark.example.com
  --no-browser`. It prints a URL and a code and waits until the person confirms them in the
  browser: give both to the person and keep the command running. Never ask for their password.
- Remember the username: images are `<username>/<name>:<tag>` and names in skills use `ada`.
- Read what the server offers before planning: `.server.features.metrics` (false: no metrics
  and no dashboards), `.server.features.public_services`, and `.server.gateway.private_url`
  (empty: services and control pages get no URL to send). A command that exits 10
  (`not_configured`) asked for a part this server runs without. Tell the person up front what
  this server cannot do instead of discovering it halfway.

## Every task follows the same loop

1. **Look before you create.** What exists and what there is room for:
   `quark whoami --json`, `quark capacity --json`, `quark queue --json`,
   `quark pipeline list --json`, `quark service list --json`. Reuse what is there.
2. **Estimate.** `quark estimate` with the job's flags and `--json` for one job, `--compare` to choose a shape,
   `quark apply -f FILE --dry-run --json` for a pipeline. Read `max_cost` (the most it can cost),
   `within_limits`, `fits_now`, `violations`, `warnings` and `suggestions`.
3. **Create once, with a key.** Pass `--idempotency-key` with a stable key you make up for this
   piece of work (`moons-2026-12-20`) on `job submit`, `apply`, `service create`,
   `dashboard create` and `control create`. Re-running the same command with the same key never
   creates a second one.
4. **Wait, bounded.** `quark job wait`, `quark pipeline wait`, `quark service wait`, always with
   `--timeout`. Exit 9 means only that the wait ended; nothing was cancelled.
5. **Report.** What you created (names and ids), its state, the URLs
   (`quark dashboard url`, `quark service url`, `quark control url`), what it cost so far
   (`.cu.used`) and the most it can cost, and how to stop it.

## Reading output

- Pass `--json` to everything you parse. stdout then holds exactly the API's JSON; notes and
  progress go to stderr.
- On failure stderr has one line, `{"error": {"code", "message", "hint", "retryable",
  "violations": [{"field", "code", "message"}], "request_id"}}`. Do what `hint` says.
- `retryable: true` was already retried by the command; try once more later at most.
- Logs stay plain text even with `--json`.

| exit | meaning | what to do |
|---|---|---|
| 0 | done (a submit: accepted, not finished) | carry on |
| 1 | the thing waited on failed | read `quark job logs` and `quark job get` |
| 2 | bad input or unschedulable | fix the fields in `violations`; retrying will not help |
| 3 | forbidden by role or policy | tell the person what was refused and why; never work round it |
| 4 | server unreachable, or outcome unknown | look before repeating; repeat only with the same `--idempotency-key` |
| 5 | not signed in | `quark auth login` |
| 6 | not found | list again; use ids from JSON |
| 7 | conflict with the current state | fetch it and decide again (`--replace` for a pipeline you own) |
| 8 | over a CU limit, quota or rate limit | shrink it or wait; never ask an admin to raise it unasked |
| 9 | a wait timed out | wait again or look at it |
| 10 | this server runs without that part (registry, metrics, dashboards, integrations, control pages) | retrying will not help: plan without it and tell the person what is missing |

Destructive commands need `--yes` when no one is at a terminal. A name several jobs share is
refused (exit 2, `ambiguous_name`): use the id. A pipeline's stage that was run again is not
such a case: its name is the newest job of that stage. Full detail: `quark explain exit-codes`,
`quark explain output`.

## Never

- Print, log or store a token or a password: no `quark auth token` in your output, no
  passwords in command lines, manifests or files you commit. Secrets go in through stdin or a
  file (`quark secret set NAME --from-file FILE`).
- Repeat a write whose outcome is unknown (exit 4) without its `--idempotency-key`.
- Raise a priority, size, `max_runtime`, replica count or limit beyond what the person asked
  for or the estimate justifies. `urgent`, `--public`, `--access open` and `--persistent` need
  the person to have asked for them.
- Spend past a limit: if the estimate is not `within_limits`, or the plan's worst case is more
  than about half of what remains this week (`.usage.week.remaining`; null means no limit), say
  so and ask.
- Cancel, delete or replace anything you did not create in this task.

## Which skill next

| task | skill |
|---|---|
| one job: sizing, priority, the queue, logs, why it waits or failed | `quark-jobs` |
| several stages together, a training pipeline, a sweep, `quark apply` | `quark-pipelines` |
| something with a URL: a service, a demo, a password, a control page | `quark-services` |
| metrics from a workload, queries, dashboards | `quark-metrics` |
| building and pushing an image | `quark-images` |
| users, limits, nodes, Cloudflare, audit (admins) | `quark-admin` |

The command explains itself: `quark explain` lists reference topics (`job-spec`,
`service-spec`, `manifest`, `compute-units`, `queue`, `dashboards`, `policy`), and every command
takes `--help` with examples. Off a terminal `quark explain TOPIC` prints JSON; read it with
`quark explain TOPIC -o table` (plain text) or take `.text`.
