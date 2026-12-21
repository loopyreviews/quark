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
quark whoami --json    # .user.username, .user.policy (limits), .usage.week / .usage.month
```

- `quark doctor` exits with the code of its first failure; each failed check has a `hint`.
- Exit 5 means not signed in. If `.items` in `quark profile list --json` is empty, ask the person for the
  server's address once, then run `quark auth login --server https://quark.example.com
  --no-browser`. It prints a URL and a code and waits until the person confirms them in the
  browser: give both to the person and keep the command running. Never ask for their password.
- A person can be signed in to several servers, each a profile; `quark profile current` prints
  the one in use. Work on that one. When they name another server, add `--profile NAME` to each
  command (names are in `quark profile list --json`). Do not run `quark profile use` unless
  asked: it changes the server for their other terminals too.
- Remember the username: images are `<username>/<name>:<tag>` and names in skills use `ada`.
- In `quark version --json`, check `.server.features.metrics` for queries and
  `.server.features.grafana` for embedded dashboard charts.
  Exit 10 (`not_configured`) means a part is unavailable. Tell the person what is missing.
- For a service or control, check `.server.gateway`. A private address needs a `private_url`
  pattern or a free port in `ports`. Check the actual `urls` in the dry-run plan.
  If the person asks for a link others can open, use `expose.public: true` (`--public`) with
  password access. This needs a domain in `.server.gateway.public_domains` and
  `.user.policy.public_services` in `quark whoami --json`. Without a private address this
  is the only way to give them a link. **Never publish unless they asked to share.** If they
  did not, use the private address. If neither address is available, tell them and ask an
  admin for a private gateway address.

## Every task follows the same loop

1. **Look before you create.** What exists and what there is room for:
   `quark whoami --json`, `quark capacity --json`, `quark queue --json`,
   `quark pipeline list --json`, `quark service list --json`. Reuse what is there.
2. **Estimate.** `quark estimate` with the job's flags and `--json` for one job, `--compare` to choose a shape,
   `quark apply -f FILE --dry-run --json` for a pipeline. Read `max_cost` (the most it can cost),
   `within_limits`, `fits_now`, `violations`, `warnings` and `suggestions` on an estimate.
   In a plan read `.jobs[].estimate` and `.services[].estimate`. In a real apply read
   `.jobs[].spec.name` and `.jobs[].id`.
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

- Pass `--json` to everything you parse. Read JSON on stdout and progress on stderr.
  A create or apply can add `.warnings` when a service or control has no address.
  Without a format flag, URL commands print one address per line even through a pipe.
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
refused (exit 2, `ambiguous_name` in the violations). Use `PIPELINE/STAGE` for the current
job or the id for a particular run. Earlier runs of that same stage alone do not clash.
Full detail: `quark explain exit-codes`, `quark explain output`.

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
