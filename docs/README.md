<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/renders/hero-dark.webp">
  <img alt="Glass tiles, each showing one part of Quark" src="images/renders/hero-light.webp">
</picture>

# Quark documentation

Quark runs your jobs and services on a shared Kubernetes cluster. It queues them fairly, charges
each one in compute units against your weekly and monthly limits, and gives services a URL. You
drive it from the dashboard, the `quark` command, or a coding agent that has Quark's skills.

## Start here

<!-- cards -->

- [Quickstart](guide/getting-started.md): install the command, sign in and run a first job.
- [Jobs](guide/jobs.md): size, submit and watch work that runs to completion.
- [Services](guide/services.md): run something with a URL and decide who can open it.
- [Pipelines](guide/pipelines.md): several jobs, services and dashboards from one file.
- [Agents](guide/cli.md): the command built for scripts and coding agents.
- [Deploy](deploy.md): install a Quark server on your cluster.

## What it does

| | |
|---|---|
| **A fair queue** | Priorities, dependencies, holds and retries. Every waiting job says why it waits. [The queue →](guide/queue.md) |
| **Compute units** | Work is charged from what it was admitted with and how long it ran, against limits per person. [Compute units →](guide/compute-units.md) |
| **Services and controls** | Replicas behind a URL, private by default, public through a tunnel, behind sign-in or a password. [Services →](guide/services.md) |
| **Images** | A registry of its own: push with Docker, or with `quark image push` and no daemon. [Images →](guide/images.md) |
| **Metrics** | Quark scrapes what workloads serve, takes what they push, and draws dashboards. [Metrics →](guide/metrics.md) |
| **Agents** | JSON output, exit codes, dry runs and safe retries, and skills for Claude Code, Codex and Muse. [Agent skills →](../skills/README.md) |

Every Quark server also serves these pages at `/docs`, with search.
