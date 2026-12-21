# Quark

A compute and job manager on top of Kubernetes.

Quark gives a shared cluster the things a team needs to share it: accounts with limits, a queue
with priorities, compute-unit accounting per person and per node, a registry to push images to,
services with a URL, and metrics dashboards for all of it. It ships as one server, a dashboard, and
a `quark` command built to be driven by coding agents as well as people.

```
quark job submit --image ada/train:3 --cpu 4 --memory 8Gi --max-runtime 6h --priority high
quark queue
quark service create --image ada/demo:1 --port 8080 --ttl 1h --public
```

## What it does

- **Accounts and policy.** Roles, per-person permissions, and limits on size, runtime and
  concurrency.
- **Compute units.** Every job and service is charged from what it was admitted with and how long
  it ran, against weekly and monthly limits per person, and tracked per node.
- **Jobs and a queue.** Priorities, dependencies (`after`), holds, retries and deadlines. The
  queue says why each job waits and when it should start.
- **Images.** A built-in OCI registry: `docker push`, or `quark image push` with no Docker daemon.
- **Services.** Replicas behind a URL, private by default. Temporary ones expire on their own;
  persistent ones stay. Public ones go out through a Cloudflare tunnel, so the cluster never has
  to face the internet, with Quark sign-in or a password in front.
- **Metrics.** Quark scrapes what workloads expose, accepts what they push, and embeds Grafana
  dashboards built from short chart specs.
- **Agents.** Every command has JSON output, stable exit codes, dry runs with cost estimates, and
  retries that cannot double-submit. `quark skills install` teaches Claude Code, Codex and other
  agents to use it.

## Using Quark

The [user guide](docs/guide/README.md) is for people who run work on Quark: getting started,
jobs and the queue, compute units, pipelines, services, metrics and dashboards, images and
administration. [examples/](examples/) has a training pipeline, a service and a sweep to copy.

Coding agents get the same from the command itself: `quark skills install` adds Quark's skills
to Claude Code, Codex and Muse, and `quark explain` lists the topics it can explain.

## Layout

See [AGENTS.md](AGENTS.md) for the map of the repository and the working agreements,
[docs/architecture.md](docs/architecture.md) for how the pieces fit, and
[docs/api.md](docs/api.md) for the API.

## Building

```
cargo build --release            # the server and the quark command
cd web && npm ci && npm run build   # the dashboard, embedded by the server
cargo test --workspace
```
