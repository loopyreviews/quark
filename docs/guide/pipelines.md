# Pipelines

A pipeline is several things that belong together, created from one file with `quark apply`:
jobs that wait for each other, the services that go with them, a dashboard and a control page.
All of it is created, or none of it.

## A manifest

```yaml
pipeline: nightly
jobs:
  - name: prepare
    image: ada/etl:4
    resources: {cpu: "2", memory: 4Gi}
    max_runtime: 30m
    volumes: [{name: nightly, path: /data, size: 20Gi}]
  - name: train
    image: ada/train:7
    after: [prepare]
    priority: high
    resources: {cpu: "8", memory: 16Gi}
    max_runtime: 4h
    retries: 2
    volumes: [{name: nightly, path: /data}]
  - name: report
    image: ada/report:2
    after: [train]
    resources: {cpu: "1", memory: 1Gi}
    max_runtime: 15m
    volumes: [{name: nightly, path: /data, read_only: true}]
dashboards:
  - name: nightly
    target: {job: train, pipeline: nightly}
    charts:
      - {title: Loss, query: 'train_loss{quark_id="$job"}'}
      - {title: CPU, query: 'rate(pod_cpu_usage_seconds_total{quark_id="$job"}[5m])', legend: '{{pod}}'}
```

Inside a manifest, jobs name each other in `after`, and dashboards and controls name the
manifest's jobs and services, by `name`. Stages share data through a volume; everything that
mounts a volume runs on the node where it was created. Every field is the same as in a job or
service spec: `quark explain manifest`.

## Check the plan, then apply

```sh
quark apply -f nightly.yaml --dry-run
```

The plan lists each job's and service's estimate, the most the jobs can cost together
(`max_cost`), what the services cost per hour (`service_rate`), the dashboards and control pages
it would make or replace, the address each service and page would get, any secret the file
names that you have not set, and anything that would be refused, with the field it is about.
Nothing is created. For the file above, with the default
weights: prepare 2 CU/h for at most 30 minutes (1 CU), train 8 CU/h for at most 4 hours (32 CU),
report 1 CU/h for 15 minutes (0.25 CU): at most 33.25 CU, usually far less, since a job pays
only for the time it runs.

```sh
quark apply -f nightly.yaml
quark pipeline get nightly           # every job with its state and reason, and the cost so far
quark pipeline wait nightly --timeout 6h
```

The dashboard's **Pipelines** page lists every pipeline with how far it got and what it used. A
pipeline's own page opens with a timeline: a row for the pipeline and for each job and service,
with a thin line while it waited and a bar while it ran, in the colour of its state, under a
ruler of clock time. Zoom it with the buttons, with Ctrl or ⌘ and the wheel, or with a pinch, and
drag to move along it. Below it, each stage is listed with its state and reason. A manifest can
also be pasted on the Pipelines page: it is checked first, with the plan and every problem under
the line it is about, then applied.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/pipeline-dark.webp">
  <img alt="A pipeline: a timeline of its jobs and its service, then each stage with its state and what it cost" src="../images/screens/pipeline-light.webp">
</picture>

## Run it again, change it, stop it

- A finished pipeline can be applied again as it is: new jobs, same name. The pipeline is then
  the new jobs, so one that failed, was fixed and applied again succeeds when they do. The jobs
  of the earlier run stay as jobs with their logs: `quark job list --pipeline nightly`.
- One stage again: `quark job retry nightly/train`. `PIPELINE/STAGE` names a stage's current
  job in every job command; its earlier runs keep their ids. The new job takes that stage's
  place in the pipeline, on its control pages and on the dashboards its manifest made. If the
  stage had failed or was stopped, the stages that failed waiting for it run again after it, so
  there is nothing to retry one by one. A stage that had succeeded runs again alone: retry the
  stages after it yourself if they should run again too.
- While it is still running, applying the same name again is refused. `--replace` cancels what
  is unfinished and applies the file again.
- `quark pipeline cancel nightly --yes` cancels its unfinished jobs and stops its services;
  finished jobs keep their results.
- `quark pipeline delete nightly --yes` removes everything it created, the jobs of earlier runs
  included. Volumes stay until you delete them with `quark volume delete`.

## A sweep

Several trainings behind one preparation step are a sweep: give each its own settings in `env`
and its own output path on the volume, the runs that matter most a higher priority and the rest
`low`, and `quark queue` shows the order they will run in. The
[sweep example](../../examples/sweep/README.md) does exactly that, and the
[training pipeline example](../../examples/training-pipeline/README.md) adds a dashboard, a
status page and a password-protected control page.

## Read next

- `quark apply --help`, `quark pipeline --help`
- `quark explain manifest`, `quark explain job-spec`, `quark explain service-spec`
