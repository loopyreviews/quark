---
name: quark-jobs
description: Submit, size, queue and watch jobs on Quark. Use it to run, train or schedule a batch job or a GPU job, choose CPU, memory, GPUs, workers and max_runtime, estimate compute units (CU) before submitting, set priority, after-dependencies, holds and retries, mount volumes and secrets, read logs, and work out why a job waits in the queue or why it failed.
---

# Jobs on Quark

A job runs to completion. It waits in the queue (priority, then submission time), starts when a
node has room and the owner's CU limits allow, and is charged its rate for as long as it runs.
Read the `quark` skill first for the loop, output and exit codes.

## 1. Size it from facts, not guesses

```sh
quark whoami --json        # .user.policy: max_cpu, max_memory, max_gpu, max_workers, max_runtime,
                           #   max_priority; .usage.week and .usage.month: used, reserved, limit, remaining
                           #   (limit and remaining are null when there is no limit)
quark capacity --json      # .free and .largest_free: the biggest single worker that fits now
quark node list --json     # per node: .free, .pool, .info.arch (when reported), .ready, .schedulable
```

- **Rate.** By default one worker costs the largest of cores x 1, GiB x 0.5 and GPUs x 10 CU per
  hour (`quark settings get --json` has the weights). So memory up to twice the cores in GiB is
  free: 4 cores with 8Gi costs the same as 4 cores with 1Gi.
- **CPU.** Ask for the cores the program actually uses. A single-process Python loop uses one;
  more is paid for and idle. Programs that use threads or processes per core scale.
- **Memory.** The data and model in memory plus a margin. A worker above its memory is killed
  with `out_of_memory`.
- **GPU.** Only if the code uses one; a GPU is 10 CU/h on its own. `--gpu` works only where a
  node's `.allocatable.gpu` is above 0. On a Mac node containers are Linux and never see the GPU
  (no Metal, no PyTorch `mps`): use `--runtime native` without `--gpu`. That needs
  `.user.policy.native_runtime` from `whoami` and `native` in a node's `.runtimes`; if the policy
  says no, tell the person to ask an admin rather than trying other images. A native job has no
  image and no volumes, runs with the node's own programs as the node's user, and shares the GPU
  with any other native job there.
- **max_runtime.** About 1.5 to 2 times the expected run, and at least about 10 minutes for a
  short job (a cold start pulls the image; cluster cores may be slower than yours). The job reserves `rate x max_runtime`
  of your weekly and monthly CU when it starts and gives back what it did not use; too long
  blocks your quota and backfill, too short ends in `timed_out`. Platform default: 4h.

Then compare shapes and pick the cheapest one that starts soon enough:

```sh
quark estimate --name train --image ada/train:1 --cpu 4 --memory 8Gi --max-runtime 1h \
    --compare cpu=2,memory=4Gi --compare cpu=8,memory=16Gi --json
```

The output is a list of `{shape, estimate}` (or `{shape, error}`), the base shape first with
`shape: {}`, then one per `--compare` with the fields it changed. Exit 0 while at least one shape
was estimated; only when every shape failed does the first error also go to stderr and set the
exit code. In each estimate:
`rate`, `max_cost` (the worst case), `fits_now`, `estimated_start`, `queue_ahead`,
`within_limits`, `week` / `month` (after reserving it), `violations` (it would be refused),
`warnings` (why it would wait) and `suggestions`. Act on them:

| you see | do |
|---|---|
| `schedulable: false` (exit 2) | no node can ever run it: ask for less per worker than `largest_free` and node `allocatable` |
| `violations` (exit 3) | a policy limit; change the field named, or tell the person |
| `within_limits: false` | it would wait for the next week or month: lower `max_runtime` or size |
| `fits_now: false`, a warning about the queue | it waits; a suggested shorter `max_runtime` may start it now as backfill |
| a suggestion "memory up to X costs nothing extra" | free headroom: take it if the job is near its memory |
| "fits N of the requested pods" | fewer workers would fit now |

`quark explain compute-units` has the arithmetic and every field.

## 2. Submit

Flags or a file (`quark explain job-spec` lists every field; flags override the file):

```sh
quark job submit --name train --image ada/train:1 --cpu 4 --memory 8Gi --max-runtime 1h \
    --priority high --retries 2 --volume data:/data:20Gi --secret hf-token:HF_TOKEN \
    --env EPOCHS=10 --idempotency-key train-2026-12-20 --json -- python train.py
quark job submit -f train.yaml --dry-run --json        # the estimate, nothing created
```

Exit 0 means accepted. Keep `.id` from the JSON and use it from then on.

`--arg X` (repeat it) passes arguments to the image's own entrypoint; a command after `--`
replaces the entrypoint. For an image whose entrypoint is the program, like the pipelines
example's `python /app/train.py`, use `--arg train` (in a file, `args: [train]`), not `-- train`.

- **Priority.** `low` for sweeps and background work, `normal` by default, `high` when the
  person asks for it or is waiting on the result, `urgent` only when they ask and their policy
  allows (`max_priority`). A job above the policy is refused with exit 3.
- **after.** `--after prepare` (repeat for several): starts only once those succeeded;
  `--after-policy finished` starts however they ended. Change later with
  `quark job after JOB OTHER...`.
- **Holds.** `quark job hold JOB` keeps a queued job from starting; `quark job release JOB`.
- **Retries.** `--retries N` re-runs a failed attempt. A node that disappears re-queues the job
  (`node_lost`) without spending a retry. `QUARK_ATTEMPT` (1, 2, ...) tells the program it runs
  again: resume from a checkpoint. `max_cost` prices one attempt; say so when you quote it for
  a job with retries.
- **Workers.** `--workers N` runs N identical pods, each with `QUARK_WORKER_INDEX` (from 0) and
  `QUARK_WORKERS`. Only use them when the program splits its own work by index. Workers may land
  on different nodes, and a volume lives on one node: do not mount one volume in a multi-worker
  job unless all workers fit on one node.
- **Volumes.** `--volume NAME:/path[:SIZE][:ro]`. Created on first use with SIZE, kept after
  the job (`quark volume list`), so later stages and retries read what earlier ones wrote. Every
  workload that mounts it runs on the node where it was created. Write checkpoints there.
- **Secrets.** Never in `--env`. `quark secret set hf-token --from-file token.txt` once (or
  stdin), then `--secret hf-token` (as `HF_TOKEN`) or `--secret hf-token:MY_VAR`.
- **Stopping.** Cancel, a deadline or preemption send SIGTERM: the program should write a
  checkpoint and exit.

## 3. Watch

```sh
quark job wait JOB --until running --timeout 30m --json   # exit 0 once it runs
quark job get JOB --json          # .state, .reason, .message, .queue.position, .queue.estimated_start, .cu
quark queue --json                # .running[].spec.name, .waiting[].job.spec.name and .waiting[].job.reason
quark job logs JOB --tail 200     # plain text; --follow streams from the first line until it ends, retries included
quark job events JOB --json       # what happened, oldest first
quark job wait JOB --timeout 2h --json   # 0 succeeded, 1 failed, 9 still going
```

## 4. Why it waits, why it failed

| `reason` | means | do |
|---|---|---|
| `pending`, `dependency`, `behind` | not looked at yet, waits on `after`, jobs ahead go first | wait; raise priority only if asked |
| `capacity` | no node has room now | wait, or a smaller shape (`estimate --compare`) |
| `quota` | it would pass the weekly or monthly CU limit | shorter `max_runtime` or smaller shape; else it starts when the window rolls over |
| `concurrency` | at `max_running_jobs` | wait, or cancel one of yours |
| `held` | held | `quark job release JOB` |
| `preempted`, `node_lost` | displaced or its node vanished | nothing: it runs again with `QUARK_ATTEMPT` + 1 |
| `exit_code` | the program failed | `quark job logs JOB --tail 200`; fix; `quark job retry JOB` |
| `out_of_memory` | over its memory | more `--memory` (check `suggestions` for free headroom) |
| `image_pull` | the image is not there | `quark image tags OWNER/NAME`; push it (`quark-images`) |
| `unschedulable` | no node can run it | smaller per-worker request |
| `dependency_failed` | an `after` job did not succeed | fix and retry that job (in a pipeline this one then runs again after it), or `--after-policy finished` |
| `deadline` | ran past `max_runtime` | more `--max-runtime` within policy, or resume from a checkpoint |
| `cluster_error` | the cluster refused or lost it | `quark job retry JOB`; tell an admin if it repeats |

`quark explain queue` is the full list. `quark job retry JOB` resubmits a finished job with the
same spec (a new id); `quark job cancel JOB --yes` stops one, keeping what it cost so far.
