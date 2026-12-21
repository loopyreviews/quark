---
name: quark-pipelines
description: Build and run multi-stage work on Quark with one manifest and `quark apply`. Use it for an end-to-end training pipeline (prepare data, train, evaluate), a hyperparameter sweep, or anything that needs several jobs, services, dashboards and control pages created together; to estimate what the whole thing costs in compute units (CU) and how it splits across stages; and to watch, replace, cancel or delete a pipeline.
---

# Pipelines on Quark

A manifest lists jobs, services, dashboards and controls under one `pipeline` name.
`quark apply` creates all of them or none. Inside the manifest, things name each other by
`name`: a job's `after`, a dashboard's `target`, a control's `jobs` and `services`. Read the
`quark` skill first; `quark-jobs` explains sizing.

## The manifest

```yaml
pipeline: moons                  # lowercase letters, digits, hyphens
jobs:                            # each a job spec: quark explain job-spec
  - name: prepare
    image: ada/moons:1
    args: [prepare]
    priority: high
    resources: {cpu: "1", memory: 512Mi}
    max_runtime: 10m
    volumes: [{name: moons, path: /data, size: 1Gi}]
  - name: train
    image: ada/moons:1
    args: [train]
    after: [prepare]
    priority: high
    resources: {cpu: "4", memory: 2Gi}
    max_runtime: 10m
    retries: 2
    volumes: [{name: moons, path: /data}]
services: []                     # each a service spec: quark explain service-spec
dashboards: []                   # {name, title, target, charts}: quark-metrics
controls: []                     # {name, title, jobs, services, actions, expose, ttl}: quark-services
```

Stages hand data to each other through a volume: the first mount creates it, later ones
reuse it, and everything that mounts it runs on the node where it was created. Specs refuse
unknown fields, so a typo fails the dry run with the field's path. `quark explain manifest` is
the reference.

## Dry run, and what it will cost

```sh
quark apply -f pipeline.yaml --dry-run --json
```

Exit 0 when the plan is ok, 2 when anything would be refused (the error lists each violation
with a field like `jobs[1].resources.cpu`), 3 for a policy refusal. The plan:

- `jobs[]` and `services[]`: `{name, estimate}` in manifest order, each estimate as in
  `quark-jobs` (`rate`, `max_cost`, `fits_now`, `estimated_start`, `warnings`, `suggestions`).
- `max_cost`: the most the jobs can cost together, in CU. Services are not in it.
- `service_rate`: CU per hour the services hold while running. Each service's own
  `estimate.max_cost` is its rate over its `ttl` (to the month's end when persistent).
- `ok`, `violations`, `warnings`.

The worst case is `max_cost` plus every service's `estimate.max_cost`. Estimates price one
attempt: a job with `retries: N` can use up to N+1 times its `max_cost`, so quote both (the
example: 2 CU, or 3.3 CU if training used both retries). Compare it with
`quark whoami --json` `.usage.week.remaining` and `.usage.month.remaining`. Jobs reserve their
`max_cost` only while they run and give back what they did not use, so the real spend is
usually far lower: say both numbers.

When the person asks for "the best compute units" or "the distribution", answer with numbers:

1. **Measure how the program scales**: time a short run locally with 1, 2, 4 and 8 processes.
   Cost per run is time × cores. The best shape is the knee: the last doubling of cores that
   still nearly halves the time. Where that is depends on the machine and is a judgement call;
   say how you chose. The example measured 1 → 4 processes at 3.5× the speed for 13%
   more core-seconds, and 8 at 5.4× for 50% more: 4 cores. With the example, use a scratch
   `DATA_DIR`, run `prepare` once, and delete `$DATA_DIR/checkpoints` before each timed run
   (otherwise it resumes, or exits 2 because `STEPS` changed); set `PROCS` and a small `STEPS`.
   Set `max_runtime` from the full run's time: 1.5 to 2 times it, and at least about 10 minutes
   for a short job, since a cold start pulls the image and cluster cores may be slower.
2. **Price the candidates**: `quark estimate -f stage.yaml --compare cpu=2,memory=2Gi
   --compare cpu=8,memory=4Gi --json` (extract one job of the manifest into `stage.yaml`). It
   gives each shape's rate, worst case, and whether and when it would start; a bigger shape that
   waits in the queue may finish later. If the server cannot estimate, work the rate out
   yourself from `quark settings get --json` `.cu`: in mode `max` a worker's rate per hour is
   the largest of cores × `cpu_core`, GiB × `memory_gib` and GPUs × `gpu`, and its worst case is
   rate × `max_runtime` in hours. If the dry run is missing too, build the whole plan that way
   (per stage, retries included). Say the figures are yours, not Quark's.
3. **Report the distribution**: the per-stage table from the dry-run plan (stage, shape, rate,
   worst case), the total worst case, the expected real spend from your timing, and what remains
   in the person's week and month.

## Apply, watch, change

```sh
quark apply -f pipeline.yaml --idempotency-key moons-2026-12-20 --json   # .jobs[].id, .dashboards[].url, .controls[].urls
quark pipeline get moons --json          # .state (running, succeeded, failed, cancelled), .jobs[].state/.reason, .cu
quark job wait train --until running --timeout 30m
quark pipeline wait moons --timeout 2h   # 0 all succeeded, 1 one failed or was cancelled, 9 still going
quark apply -f pipeline.yaml --replace --idempotency-key moons-2026-12-20-b   # cancel what is unfinished, apply again
quark pipeline cancel moons --yes        # cancels its unfinished jobs, stops its services
quark pipeline delete moons --yes        # removes what it created; cancel first
```

Applying a pipeline name again while its earlier jobs are unfinished is refused (exit 7);
`--replace` is the explicit way to redo it. A finished pipeline can be applied again as is.
Volumes outlive the pipeline: a rerun finds the data and checkpoints, and
`quark volume delete NAME --yes` removes them when the person is done.

A pipeline is its newest work, one job per stage. When a stage fails: read its log
(`quark job logs STAGE`), fix the cause, then either apply the manifest again (every stage runs
again) or run only that stage again with `quark job retry STAGE`. What waited on it had failed
with `dependency_failed`, and is submitted again after it by that one retry: do not retry those
yourself, or they run twice. The same goes for a stage stopped and started from a control page.
Either way the new jobs take the old ones' places, and `quark pipeline get` and `wait` follow
them, as do the pipeline's control pages and the dashboards its manifest made: a pipeline that
failed once does not stay failed. The replaced jobs stay readable with
`quark job list --pipeline moons` until `quark pipeline delete`.

## The end-to-end training pipeline

The request "build a training pipeline, queue it in Quark at high priority, estimate the best
CU to spend and the distribution, set up a dashboard, and send me the metrics dashboard and a
small password-protected service with stop and start" maps to these steps. A complete working
example ships with this skill: `quark skills show quark-pipelines example/pipeline.yaml`, and
`example/train.py`, `example/quarkmetrics.py`, `example/Dockerfile`. Copy it, then adapt.

"A small service with password protection that gives me actions like stop and start" is a
**control page**: a page of buttons behind a password, which holds no CU. The example also runs
`moons-status`, a small status page (0.25 CU/h for its 4h ttl) that shows the run's progress and
that the control page can restart. Keep it when the person would want to see progress outside
the dashboard, and say what it costs; drop it and the `restart` action otherwise.

1. **Check** (`quark` skill): `quark doctor --json`, `quark version --json` (metrics and a
   gateway URL are needed for the dashboard and the control page), `quark whoami --json`
   (username, `max_priority` must allow `high`, CU remaining), `quark node list --json`
   (architecture, free cores and memory, GPUs).
2. **Write the program** with stages selected by an argument (`prepare`, `train`,
   `evaluate`). The trainer must checkpoint to the volume, resume from the checkpoint when it
   starts again (`QUARK_ATTEMPT` above 1, or a control page's start), checkpoint on SIGTERM,
   and push its metrics (`quark-metrics`: loss, learning rate, throughput). Run it locally on a
   small setting before spending CU.
3. **Build and push** the image for the nodes' architecture (`quark-images`), with a new tag
   per build: `quark image push ada/moons:1 --from moons.tar`. If the architecture cannot be
   read, build for both `linux/arm64` and `linux/amd64`.
4. **Create the control page's password** without it ever appearing in a command or your
   output (`quark-services`). Any file only the person can read will do:

   ```sh
   mkdir -p ~/.config/quark && (umask 077; openssl rand -base64 18 > ~/.config/quark/moons-control.password)
   quark secret set moons-control-password --from-file ~/.config/quark/moons-control.password
   ```

5. **Size the training stage** with `quark estimate` and `--compare`, and set `priority: high` on every
   job of the pipeline, since the person asked for the whole thing at high priority.
6. **Write the manifest** with the three jobs, a status service if the person wants one, a
   dashboard (`quark-metrics`) and a control page with `actions: [start, stop, restart, logs]`
   and `expose: {access: {mode: password, secret: moons-control-password}}`.
7. **Dry run**, check the worst case against what remains, then **apply** with a key.
8. **Wait** until the training job runs (`quark job wait train --until running --timeout 30m`),
   then **send** the person:
   - the dashboard link: `quark dashboard url moons`
   - the control page link: `quark control url moons`, and where the password file is (never
     its contents)
   - the status service link if there is one: `quark service url moons-status`
   - the plan: per stage the shape, rate and worst case; the total worst case; what it has
     used so far (`quark pipeline get moons --json` `.cu.used`)
   - how to stop everything: the control page, or `quark pipeline cancel moons --yes`.

A sweep is the same manifest with several training jobs after one `prepare`, each with its
own settings in `env` and its own checkpoint directory; give the important runs a higher
priority and the rest `low`, and `quark queue --json` shows the order they will run in.
