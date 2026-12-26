<p align="center">
  <img src="brand/renders/header-light.jpg" alt="Quark" width="100%">
</p>

<p align="center">
  <strong>A compute and job manager on top of Kubernetes.</strong>
</p>

<p align="center">
  <a href="docs/README.md">Documentation</a> ·
  <a href="examples/README.md">Examples</a> ·
  <a href="docs/deploy.md">Deploy</a> ·
  <a href="docs/api.md">API</a> ·
  <a href="docs/architecture.md">Architecture</a> ·
  <a href="skills/README.md">Agent skills</a>
</p>

---

Quark gives a shared cluster the things a team needs to share it: accounts with limits, a queue
with priorities, compute-unit accounting per person and per node, a registry to push images to,
services with a URL, and metrics dashboards for all of it. It ships as one server, a dashboard,
and a `quark` command built to be driven by coding agents as well as people.

```sh
quark job submit --name train --image ada/train:3 --cpu 4 --memory 8Gi --max-runtime 6h --priority high
quark queue
quark service create --name demo --image ada/demo:1 --port 8080 --cpu 1 --memory 1Gi --ttl 1h --public
```

## What it does

| | |
|---|---|
| **Accounts and policy** | Roles, per-person permissions, and limits on size, runtime and concurrency. [Administration →](docs/guide/administration.md) |
| **Compute units** | Every job and service is charged from what it was admitted with and how long it ran, against weekly and monthly limits per person, and tracked per node. [Compute units →](docs/guide/compute-units.md) |
| **Jobs and a queue** | Priorities, dependencies (`after`), holds, retries and deadlines. The queue says why each job waits and when it should start. [Jobs and the queue →](docs/guide/jobs.md) |
| **Pipelines** | Several jobs, services and dashboards applied from one file. [Pipelines →](docs/guide/pipelines.md) |
| **Images** | A built-in OCI registry: `docker push`, or `quark image push` with no Docker daemon. [Images →](docs/guide/images.md) |
| **Services** | Replicas behind a URL, private by default. Temporary ones expire on their own; persistent ones stay. Public ones go out through a Cloudflare tunnel, so the cluster never has to face the internet, with Quark sign-in or a password in front. [Services →](docs/guide/services.md) |
| **Metrics** | Quark scrapes what workloads expose, accepts what they push, and embeds Grafana dashboards built from short chart specs. [Metrics and dashboards →](docs/guide/metrics.md) |
| **Agents** | Every command has JSON output, stable exit codes, dry runs with cost estimates, and retries that cannot double-submit. `quark skills install` teaches Claude Code, Codex and Muse to use it. [Agent skills →](skills/README.md) |

## Get started

**Run work on Quark.** Install the command, sign in and run a first job with the
[Quickstart](docs/guide/getting-started.md):

```sh
brew install breezyindustries/quark/quark
quark auth login --server https://quark.example.com
quark doctor
quark whoami
```

Then copy one of the [examples](examples/README.md): a training pipeline, a service, and a
sweep. The command explains itself too: `quark explain` lists the topics it can explain, and
every command takes `--help`.

**Hand it to a coding agent.** `quark skills install` adds Quark's skills to Claude Code, Codex
and Muse. [skills/](skills/README.md) lists what each one covers.

**Run a Quark server.** [Deploy](docs/deploy.md) installs it on a cluster with the Helm chart in
[`deploy/chart`](deploy/chart/values.yaml), and [Configuration](docs/configuration.md) lists
every setting.

## Documentation

| Document | For |
|---|---|
| [Documentation](docs/README.md) | Everything below, as a site: every Quark server serves it at `/docs`, built from these files by [`web/docs-site`](web/docs-site/README.md). |
| [User guide](docs/guide/README.md) | People who run work on Quark: [quickstart](docs/guide/getting-started.md), [jobs](docs/guide/jobs.md), [the queue](docs/guide/queue.md), [compute units](docs/guide/compute-units.md), [pipelines](docs/guide/pipelines.md), [services](docs/guide/services.md), [metrics](docs/guide/metrics.md), [images](docs/guide/images.md) and [administration](docs/guide/administration.md). |
| [Examples](examples/README.md) | Working pipelines, services and sweeps to copy. |
| [Agent skills](skills/README.md) | What the skills shipped with the command teach coding agents. |
| [Deploy](docs/deploy.md) | Installing, upgrading and backing up a server. |
| [Configuration](docs/configuration.md) | The server's settings. |
| [Architecture](docs/architecture.md) | How the pieces fit: the one server, its crates, the decisions behind them, and its controllers. |
| [API](docs/api.md) | Every route and the types it takes and returns. |
| [CLI reference](docs/cli.md) | Every command and flag of `quark`, from its own help. |
| [Releasing](docs/releasing.md) | Cutting a release of the command: the tag, what it publishes, and the Homebrew tap. |
| [Dashboard](web/README.md) | Developing the web dashboard. |
| [Brand](brand/README.md) | The mark, the lockup, their colours, and the renders. |
| [AGENTS.md](AGENTS.md) | The map of the repository and the working agreements. |

## Building

```sh
cargo build --release               # the server and the quark command
cd web && npm ci && npm run build   # the dashboard, embedded by the server
cargo test --workspace
```

Before calling a change done, read [AGENTS.md](AGENTS.md): formatting, lints and tests that
must pass, how a change to the API contract is made, and how to sign off a commit.

## License

Quark is released under the [MIT license](LICENSE).
