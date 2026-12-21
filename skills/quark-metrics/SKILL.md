---
name: quark-metrics
description: Get metrics out of workloads on Quark and onto dashboards. Use it to expose or push Prometheus metrics from a job or service (loss, accuracy, learning rate, throughput, requests), query them with PromQL, build a metrics dashboard for a training run or a service, and send someone the dashboard link.
---

# Metrics and dashboards on Quark

Quark collects Prometheus metrics from workloads, labels every series with the workload it came
from, and draws dashboards (embedded Grafana) from short chart specs. Read the `quark` skill
first.

## Getting metrics in: scrape or push

**Scrape**, for anything that serves HTTP anyway (a service): serve the Prometheus text
format and say where in the spec. Quark scrapes it every 15s while the workload runs.

```yaml fragment
metrics: {port: 8080, path: /metrics, interval: 15s}    # flags: --metrics-port, --metrics-path
```

**Push**, for jobs: Quark sets `QUARK_METRICS_URL` and `QUARK_METRICS_TOKEN` in every workload.
POST the whole current set of series in the text format, every 10 to 60 seconds. A series not
pushed again within 5 minutes is dropped, so always send all of them. At most 1 MiB and 5000
series per push; no series twice in one push. Pushing must never stop the work: log a failure
and carry on.

Python, standard library only (a fuller version: `quark skills show quark-pipelines
example/quarkmetrics.py`):

```python
import os, urllib.request

def push_metrics(values):
    """values: {"train_loss": 0.31, "train_learning_rate": 0.002, ...}"""
    url = os.environ.get("QUARK_METRICS_URL")
    if not url:                      # not on Quark: do nothing
        return
    body = "".join(f"# TYPE {k} gauge\n{k} {float(v)!r}\n" for k, v in values.items())
    req = urllib.request.Request(url, data=body.encode(), method="POST", headers={
        "Authorization": "Bearer " + os.environ["QUARK_METRICS_TOKEN"],
        "Content-Type": "text/plain; version=0.0.4"})
    try:
        urllib.request.urlopen(req, timeout=5).read()
    except OSError as e:             # HTTPError and URLError are OSErrors
        print(f"metrics push failed: {e}", flush=True)
```

Shell, inside a workload that has `curl`:

```sh
printf '# TYPE backup_bytes gauge\nbackup_bytes %s\n# TYPE backup_files gauge\nbackup_files %s\n' \
    "$BYTES" "$FILES" |
  curl -sS --fail-with-body -X POST "$QUARK_METRICS_URL" \
    -H "Authorization: Bearer $QUARK_METRICS_TOKEN" \
    -H 'Content-Type: text/plain; version=0.0.4' --data-binary @- || true
```

Name metrics in lowercase with underscores and a unit suffix where there is one
(`_seconds`, `_bytes`, `_total` for counters). Do not start names with `quark_` and do not send
`quark_*` labels: Quark adds its own.

## Labels and queries

Every series a workload serves or pushes carries `quark_owner`, `quark_kind` (`job` or
`service`), `quark_id`, `quark_name` and `quark_pipeline`. Select by them; your queries only
ever see your own series.

```sh
quark metrics query 'train_loss{quark_name="train"}' --json                 # instant
quark metrics query 'train_loss{quark_pipeline="moons"}' --since 1h --json  # range
```

The platform adds figures about the work itself:

- `pod_cpu_usage_seconds_total` (use `rate(...[5m])` for cores in use) and
  `pod_memory_working_set_bytes`, per pod, measured by the node. **These carry `quark_id` and
  `pod` but not `quark_name` or `quark_pipeline`: select them by `quark_id`.** A selector on the
  name or pipeline returns nothing for them.
- `quark_workload_cu_used`: compute units a running workload has used so far, with every label.
- `quark_owner_cu_rate` (CU per hour held now) and `quark_cu_used{window="week"|"month"}`.

`--job`, `--service` and `--pipeline` take a name (or an id) and let the query say `$job`,
`$service` (the id, for `quark_id`) and `$pipeline`, so no id needs looking up:

```sh
quark metrics query 'rate(pod_cpu_usage_seconds_total{quark_id="$job"}[5m])' --job moons/train --since 30m --json
quark metrics query 'quark_workload_cu_used{quark_pipeline="$pipeline"}' --pipeline moons --json
```

An empty result right after starting is normal: wait for the first push or scrape. If a
scraped workload stays empty, ask whether the scrape works: `up{quark_id="$job"}` with
`--job <name>` is 1 when it does and 0 when the port, the path or the format is wrong.

**A workload's series end with it.** Its last pushed values are read once more as it ends, and
then there is nothing left to read, so an instant query about a finished job is empty. Ask over
a range, or for the last value in one:

```sh
quark metrics query 'train_loss{quark_id="$job"}' --job moons/train --since 2h --json
quark metrics query 'last_over_time(eval_accuracy{quark_pipeline="$pipeline"}[2h])' --pipeline moons --json
```

Pushed values are read every 15 seconds: a job that runs for less leaves one reading, and a
line on a chart needs a run of a minute or more.

## Dashboards

A dashboard has a `name`, a `title`, a `target` (`job`, `service` and/or `pipeline`: ids, or
names inside a manifest) and up to 48 `charts`. In a query, `$job` and `$service` become the
target's id (match it with `quark_id`) and `$pipeline` the pipeline name (match it with
`quark_pipeline`). A chart is `title`, `query`, `kind` (`timeseries`, the default, `stat`,
`gauge`, `bar`, `table`), `unit` (Grafana units: `short`, `percentunit`, `bytes`, `s`,
`reqps`), `legend` (`{{quark_name}}`) and `width` (out of 24, default 12).

A dashboard of a job or a pipeline opens on that work's own run (the **Run** range, beside 1h
to 30d) and refreshes by itself while it runs. `stat`, `gauge`, `bar` and `table` show the
latest values in the range on screen: on Run the last value of every series in the run, so a
stage that is over keeps its final numbers; on a range that ends now, what reports now, or what
last reported in it when nothing does. A dashboard made in a pipeline's manifest follows its
stage: when the stage is run again (`quark job retry`, start on a control page), its `$job` is
the new job.

A first dashboard for a training run, as it goes in a manifest:

```yaml fragment
dashboards:
  - name: moons
    title: Moons training
    target: {job: train, pipeline: moons}
    charts:
      - {title: Training loss, query: 'train_loss{quark_id="$job"}'}
      - {title: Batch accuracy, query: 'train_accuracy{quark_id="$job"}', unit: percentunit}
      - {title: Learning rate, query: 'train_learning_rate{quark_id="$job"}'}
      - {title: Throughput, query: 'train_samples_per_second{quark_id="$job"}'}
      - {title: Held-out accuracy, query: 'eval_accuracy{quark_pipeline="$pipeline"}', kind: stat, unit: percentunit, width: 6}
      - {title: CPU, query: 'rate(pod_cpu_usage_seconds_total{quark_id="$job"}[5m])', legend: '{{pod}}'}
      - {title: Memory, query: 'pod_memory_working_set_bytes{quark_id="$job"}', unit: bytes, legend: '{{pod}}'}
      - {title: Compute units used, query: 'quark_workload_cu_used{quark_id="$job"}', kind: stat, width: 6}
      - {title: Compute units per hour held, query: quark_owner_cu_rate, kind: stat, width: 6}
```

Outside a manifest, supply at least one chart. Choose one create command. For the file
form put a single dashboard spec in `dashboard.yaml`, with `name: train` and target
`{job: moons/train}`. To edit, save only the spec:

```sh
quark dashboard create -f dashboard.yaml --idempotency-key train-dash-2026-12-20 --json
quark dashboard create --name train --job moons/train \
    --chart 'title=Loss;query=train_loss{quark_id="$job"}' \
    --chart 'title=Accuracy;query=train_accuracy{quark_id="$job"};kind=stat;unit=percentunit'
quark dashboard get train --json | jq .spec > train.json     # edit, then:
quark dashboard update train -f train.json
```

## The link to send

`quark dashboard url train` prints the dashboard's page; the person opens it signed in to
Quark. (`--embed` gives the bare Grafana view for putting in a frame.) Before sending it,
check that the charts have data: `quark metrics query` the first chart's query. The compute
units a job has used are in `quark job get JOB --json` `.cu.used`; send that number alongside.
`quark explain dashboards` is the reference.
