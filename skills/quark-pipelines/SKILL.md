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

Exit 0 for an accepted plan, 2 for a refused plan (including policy violations). The error
lists fields like `jobs[1].resources.cpu`. Read these fields on the plan:

- `jobs[]` and `services[]`: `{name, estimate}` in manifest order, each estimate as in
  `quark-jobs` (`rate`, `max_cost`, `fits_now`, `estimated_start`, `warnings`, `suggestions`).
- `dashboards[]` and `controls[]` give `name` and `action` (`create` or `replace`).
  `.services[].urls` and `.controls[].urls` list `{url, public}`. An empty array means no
  gateway address. Set the secrets named in `.missing_secrets`, then dry run again.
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

1. **Measure how the program scales.** Time the same work locally with 1, 2, 4 and 8
   processes. Use a quiet machine. Increase the work until even the fastest run lasts at
   least a minute and worker startup takes under a tenth of it. Repeat each size at least
   three times, alternating the order. Compare medians and ranges. If the ranges overlap
   or the machine is busy, report the uncertainty and repeat when idle. Compare time ×
   cores and stop doubling when it no longer nearly halves the time.
   For the example, use a scratch `DATA_DIR`, run `prepare` once and clear only that scratch
   directory's `checkpoints` before each run. Vary `PROCS` with the same `STEPS`.
   Cluster machines may be faster or slower than the laptop. Start with `max_runtime` at
   1.5 to 2 times the projected full run, at least 10 minutes for a short job. For next time
   use the finished job's own `.started_at`, `.finished_at` and `.cu.used` from
   `quark job get moons/train --json`.
2. **Price the candidates**: `quark estimate -f stage.yaml --compare cpu=2,memory=2Gi
   --compare cpu=8,memory=4Gi --json`. Copy one job to `stage.yaml` first. Leave out dependencies
   like `after: [prepare]` and mounts that need a volume not yet created. The command gives
   each shape's rate, worst case, and whether and when it would start. A bigger shape that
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
quark apply -f pipeline.yaml --idempotency-key moons-2026-12-20 --json > applied.json
jq -r '.jobs[] | [.spec.name, .id] | @tsv' applied.json
jq -r '.dashboards[].url, .controls[].urls[].url, .services[].urls[].url' applied.json
quark pipeline get moons --json          # .state, .jobs[].spec.name, .jobs[].state, .jobs[].reason, .cu.used
quark job wait moons/train --until running --timeout 30m
quark pipeline wait moons --timeout 2h   # 0 all succeeded, 1 one failed or was cancelled, 9 still going
quark apply -f pipeline.yaml --replace --idempotency-key moons-2026-12-20-b   # cancel what is unfinished, apply again
quark pipeline cancel moons --yes        # cancels its unfinished jobs, stops its services
quark pipeline delete moons --yes        # removes what it created; cancel first
```

Applying a pipeline name again while its earlier jobs are unfinished is refused (exit 7);
`--replace` is the explicit way to redo it. Use it also to replace existing services, dashboards
or controls. Check first with `quark apply -f pipeline.yaml --replace --dry-run --json`.
Volumes outlive the pipeline: a rerun finds the data and checkpoints, and
`quark volume delete NAME --yes` removes them when the person is done.

A pipeline has one current job per stage. Use `moons/train` for that job and its id for
a particular run. After a failure, read `quark job logs moons/train` and fix the cause.

- **Start after Stop or failure** submits that stage again, just like `quark job retry moons/train`.
  Stages that failed waiting for it (`dependency_failed`) or still need its success are
  submitted again after it. Leave them to Quark. Held and cancelled stages stay put, as do
  stages blocked by another failed job.
- **Start after success** runs that stage alone. A successful evaluation stays as it was.
  To evaluate again, retry that stage itself with `quark job retry moons/evaluate`. A stage
  still blocked on an older failed run can also come back.

The pipeline, its control pages and dashboards follow the new jobs. Earlier runs stay in
`quark job list --pipeline moons` until the pipeline is deleted.

## The end-to-end training pipeline

The request "build a training pipeline, queue it in Quark at high priority, estimate the best
CU to spend and the distribution, set up a dashboard, and send me the metrics dashboard and a
small password-protected service with stop and start" maps to these steps. A complete working
example ships with this skill: `quark skills show quark-pipelines example/pipeline.yaml`, and
`example/train.py`, `example/quarkmetrics.py`, `example/Dockerfile`. Copy it, then adapt.

"A small service with password protection that gives me actions like stop and start" is a
**control page**: a page of buttons behind a password, which holds no CU. The example also runs
`moons-status`, a small status page (0.25 CU/h for its 4h ttl) that shows the run's progress and
that the control page can restart. Keep it when the person wants progress outside the
dashboard and say what it costs. Otherwise remove the service, the control's `services` list
and its `restart` action. Grant only the actions the person requested.

1. **Check** (`quark` skill): `quark doctor --json`, `quark version --json` (metrics for
   the dashboard and an address for the control page), `quark whoami --json`
   (username, `.user.policy.max_priority` must allow `high`, CU remaining), `quark node list --json`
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
   dashboard (`quark-metrics`) and a control page with `actions: [start, stop]`
   and `expose: {access: {mode: password, secret: moons-control-password}}`.
   Check `.server.gateway` in `quark version --json`. A private URL needs a `private_url` pattern
   or a free port in `ports`. For a link others can open, set `public: true` under `expose` on
   each page they asked to share, keeping password access. It needs a ready domain in
   `.server.gateway.public_domains` and `.user.policy.public_services` in `quark whoami --json`.
   Without a private address this is the only way to get a link. Never publish without a
   request to share. If you cannot give them a URL, say so before applying.
7. **Dry run**, check the worst case against what remains, then **apply** with a key.
8. **Wait** until the training job runs (`quark job wait moons/train --until running --timeout 30m`),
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
