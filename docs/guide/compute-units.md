# Compute units and limits

Everything you run is charged in compute units (CU). A CU is one hour of one unit of rate, and
a workload's rate comes from the resources it was admitted with, never from what it happened to
use. Ask for 8 cores and use one, and you pay for 8.

## The rate

With the default weights, the rate of one worker or replica is the largest of:

| resource | CU per hour |
|---|---|
| one CPU core | 1 |
| one GiB of memory | 0.5 |
| one GPU | 10 |

Multiply by the number of workers or replicas. Your admin may have changed the weights:
`quark settings get` shows them.

| asks for | rate |
|---|---|
| 1 core, 512Mi | max(1, 0.25) = **1 CU/h** |
| 4 cores, 8Gi | max(4, 4) = **4 CU/h**: the 8Gi comes free with the 4 cores |
| 2 cores, 16Gi | max(2, 8) = **8 CU/h**: memory sets the price |
| 4 cores, 16Gi, 1 GPU | max(4, 8, 10) = **10 CU/h** |
| 4 workers of 2 cores, 4Gi | 4 x max(2, 2) = **8 CU/h** |

So memory up to twice the cores (in GiB) costs nothing extra, and cores beyond what the
program uses are paid for and idle. `quark estimate` says when a shape could have more memory
or CPU at the same rate.

## Jobs reserve, then pay for what they ran

When a job starts it reserves `rate x max_runtime` from your weekly and monthly limits. When it
ends it is charged for the time it actually ran, and the rest goes back.

A job of 4 cores and 8Gi (4 CU/h) with `--max-runtime 2h` reserves 8 CU when it starts. It
finishes after 50 minutes: it is charged 4 x 50/60 = 3.33 CU, and 4.67 CU are freed.

A `max_runtime` far above what the job needs does not cost more in the end, but while the job
runs the reservation blocks your limit for other work, and a long reservation is harder for
the queue to fit in early.

## Services pay while they run

A service is charged its rate for every hour its replicas run. A temporary service of 0.5 cores
and 512Mi (0.5 CU/h) with a 2-hour lifetime costs at most 1 CU. The same service persistent
with two replicas costs 1 CU/h: 24 CU a day, about 720 in a 30-day month. Stopping a service
(`quark service stop`) stops its charge.

## Weekly and monthly limits

Each user has a weekly and a monthly limit (members: 500 and 1500 CU by default). Weeks start
on Monday at 00:00 UTC; months are calendar months in UTC. A reservation counts only up to the
end of the window it is in.

```sh
quark whoami      # used, reserved, limit and remaining, for this week and this month
quark usage       # the same, with your current rate
quark usage --by kind --from 2026-12-01T00:00:00Z --step 1d    # a series: jobs and services
```

The dashboard's **Usage** page (`g u`) draws the same: your week and month against your limits,
and units over time by kind, workload or node.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/usage-dark.webp">
  <img alt="The usage page: units per day and the week and month against their limits" src="../images/screens/usage-light.webp">
</picture>

Say on Monday you have used 120 CU and running work reserves 40: 340 remain this week. A job of
16 CU/h with `--max-runtime 24h` would reserve 384, so it waits with reason `quota` until next
Monday. With `--max-runtime 21h` it reserves 336 and starts now. The estimate works this out
for you: its `suggestions` include the longest `max_runtime` that would start now.

A service that would take you past a limit is suspended (state `suspended`) and comes back
when the window rolls over.

## Reading an estimate

```sh
quark estimate --name train --image ada/train:1 --cpu 4 --memory 8Gi --max-runtime 2h
quark apply -f pipeline.yaml --dry-run       # the same for every item of a pipeline
```

- `rate` and `max_cost`: CU per hour, and the most it can cost (`rate x max_runtime`; for a
  service, rate times its lifetime, or to the end of the month when persistent).
- `fits_now`, `estimated_start`, `queue_ahead`: when it would start.
- `week`, `month`, `within_limits`: your windows after reserving it.
- `violations`: what your policy refuses. `warnings` and `suggestions`: why it would wait,
  and how to start sooner or pay less.

## Read next

- `quark estimate --help`, `quark usage --help`, `quark whoami --help`
- `quark explain compute-units`, `quark explain policy`
