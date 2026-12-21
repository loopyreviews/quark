# Using Quark

Quark runs your jobs and services on a shared Kubernetes cluster, queues them fairly, and
charges each one in compute units against your weekly and monthly limits. You drive it with the
`quark` command, the dashboard, or a coding agent that has the `quark` skills.

1. [Quickstart](getting-started.md): install the command, sign in, run a first job.
2. [The dashboard](dashboard.md): its pages, the command palette and keys, your account.
3. [Jobs](jobs.md): sizing, submitting and watching work.
4. [The queue and priorities](queue.md): priorities, dependencies, holds, why a job waits.
5. [Pipelines](pipelines.md): several jobs, services and dashboards from one file.
6. [Images](images.md): building and pushing what you run.
7. [Volumes and secrets](volumes-and-secrets.md): data between jobs, tokens and passwords.
8. [Services and sharing them](services.md): URLs, passwords, temporary and persistent.
9. [Controls](controls.md): pages with buttons for people who do not use the command.
10. [Domains](domains.md): private and public addresses, and integrations.
11. [Metrics](metrics.md): getting numbers out of your work.
12. [Dashboards](dashboards.md): charts about a job, a service or a pipeline.
13. [Compute units and limits](compute-units.md): what things cost, with worked numbers.
14. [The CLI](cli.md): profiles for several servers, output, exit codes, dry runs and retries.
15. [Administration](administration.md): users, limits, nodes and Cloudflare, for admins.

Runnable examples are in [`examples/`](../../examples/README.md). The API is described in
[docs/api.md](../api.md), and every command in the [CLI reference](../cli.md); the command
describes itself with `quark explain` and `--help`. Every Quark server serves these pages at
`/docs`.
