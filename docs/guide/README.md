# Using Quark

Quark runs your jobs and services on a shared Kubernetes cluster, queues them fairly, and
charges each one in compute units against your weekly and monthly limits. You drive it with the
`quark` command, the dashboard, or a coding agent that has the `quark` skills.

1. [Getting started](getting-started.md): install the command, sign in, run a first job.
2. [Jobs and the queue](jobs.md): sizing, priorities, dependencies, why a job waits.
3. [Compute units and limits](compute-units.md): what things cost, with worked numbers.
4. [Pipelines](pipelines.md): several jobs, services and dashboards from one file.
5. [Services and sharing them](services.md): URLs, passwords, temporary and persistent.
6. [Metrics and dashboards](metrics.md): getting numbers out of your work.
7. [Images](images.md): building and pushing what you run.
8. [Administration](administration.md): users, limits, nodes and Cloudflare, for admins.

Runnable examples are in [`examples/`](../../examples/README.md). The API is described in
[docs/api.md](../api.md); the command describes itself with `quark explain` and `--help`.
