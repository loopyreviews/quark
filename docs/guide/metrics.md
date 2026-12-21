# Metrics and dashboards

Quark collects Prometheus metrics from your jobs and services and draws dashboards from short
chart specs. Every series is labelled with the workload it came from, and you only ever see
your own.

## Getting numbers out of your work

**A service** that serves HTTP can serve its metrics too, in the Prometheus text format. Say
where in its spec and Quark scrapes it:

```sh
quark service create --name api --image ada/api:3 --port 8000 --cpu 1 --memory 1Gi \
    --metrics-port 8000 --metrics-path /metrics
```

A job that listens on a port can be scraped the same way, with the same two flags. An answer
that carries no `Content-Type` is read as the text format, so a file behind any web server
will do. `up` says whether the last scrape worked, 1 or 0:

```sh
quark metrics query 'up{quark_id="$service"}' --service api
```

**A job** pushes them. Quark sets `QUARK_METRICS_URL` and `QUARK_METRICS_TOKEN` in every
workload; POST the text format there, with the token as a bearer token, every 10 to 60 seconds:

```python
import os, urllib.request

def push(values):
    url = os.environ.get("QUARK_METRICS_URL")
    if not url:
        return
    body = "".join(f"# TYPE {k} gauge\n{k} {float(v)!r}\n" for k, v in values.items())
    req = urllib.request.Request(url, data=body.encode(), method="POST", headers={
        "Authorization": "Bearer " + os.environ["QUARK_METRICS_TOKEN"],
        "Content-Type": "text/plain; version=0.0.4"})
    try:
        urllib.request.urlopen(req, timeout=5).read()
    except OSError as e:
        print("metrics push failed:", e)

push({"train_loss": 0.31, "train_learning_rate": 0.002})
```

Send every series each time: one that is not pushed again for five minutes is dropped. The
[training example](../../examples/training-pipeline/quarkmetrics.py) has a complete version.

## The labels

Quark adds `quark_owner`, `quark_kind` (`job` or `service`), `quark_id`, `quark_name` and
`quark_pipeline` to every series a workload serves or pushes. Your queries only ever see your
own series.

It also keeps figures about the work itself:

| Series | What | Select it by |
|---|---|---|
| `pod_cpu_usage_seconds_total` | CPU seconds a pod has used, measured by its node. `rate(...[5m])` is cores in use. | `quark_id` (and `pod`) |
| `pod_memory_working_set_bytes` | Memory a pod holds, measured by its node. | `quark_id` (and `pod`) |
| `quark_workload_cu_used` | Compute units a running workload has used so far. | any label |
| `quark_owner_cu_rate` | Compute units per hour you hold now. | |
| `quark_cu_used` | Compute units you used this `window` (`week` or `month`). | `window` |

The two the node measures know a pod's workload by id only, not by name or pipeline. So that
you need not look ids up, `--job`, `--service` and `--pipeline` take your name for a thing and
let the query say `$job`, `$service` (its id) and `$pipeline`:

```sh
quark metrics query 'train_loss{quark_name="train"}'
quark metrics query 'rate(pod_cpu_usage_seconds_total{quark_id="$job"}[5m])' --job train --since 2h
quark metrics query 'quark_workload_cu_used{quark_pipeline="$pipeline"}' --pipeline nightly
```

To see CPU for everything in a pipeline, by name, join the node's figures to Quark's record of
each pod:

```sh
quark metrics query 'rate(pod_cpu_usage_seconds_total[5m]) * on(pod) group_left(quark_name) quark_pod_info{quark_pipeline="$pipeline"}' --pipeline nightly --since 2h
```

## Work that is over

A workload's series end with it. Its last pushed values are read once more as it ends, and
then there is nothing left to read, so an instant query about a finished job is empty. Ask over
a range, or for the last value in one:

```sh
quark metrics query 'train_loss{quark_id="$job"}' --job train --since 2h
quark metrics query 'last_over_time(eval_accuracy{quark_pipeline="$pipeline"}[2h])' --pipeline nightly
```

Pushed values are read every 15 seconds, so a job that runs for less leaves one reading.

## Dashboards

A dashboard is a list of charts about a target: a job, a service or a pipeline. In a chart's
query, `$job` and `$service` stand for the target's id and `$pipeline` for its name.

```yaml
name: train
title: Training run
target: {job: j-4kz7n2qf8m}
charts:
  - {title: Loss, query: 'train_loss{quark_id="$job"}'}
  - {title: Accuracy, query: 'train_accuracy{quark_id="$job"}', kind: stat, unit: percentunit, width: 6}
  - {title: Learning rate, query: 'train_learning_rate{quark_id="$job"}', width: 6}
  - {title: Memory, query: 'pod_memory_working_set_bytes{quark_id="$job"}', unit: bytes, legend: '{{pod}}'}
  - {title: Compute units used, query: 'quark_workload_cu_used{quark_id="$job"}', kind: stat, width: 6}
```

```sh
quark dashboard create -f dashboard.yaml
quark dashboard create --name train --job train     # the default charts for a job
quark dashboard url train                           # the link to share
```

Chart kinds are `timeseries` (the default), `stat`, `gauge`, `bar` and `table`; widths are
columns out of 24. In a pipeline the dashboard goes in the manifest and names its job by name
([pipelines](pipelines.md)). To change one, `quark dashboard get train -o yaml > train.yaml`,
edit it, and `quark dashboard update train -f train.yaml`.

The page of a job's or a pipeline's dashboard opens on that work's own run: **Run**, beside the
ranges from 1h to 30d, is from its first start to its last end, and the page refreshes by
itself while the work runs. A `stat`, `gauge`, `bar` or `table` shows the latest values in the
range on screen. On Run that is the last value of every series in the run, so a stage that is
over keeps its final numbers beside the ones still running. On a range that ends now it is
what reports now, or what last reported in the range when nothing does. A line is drawn where
its series has readings and left open where it has none. The Grafana view follows the page:
the same range, refresh and theme, and its panels of latest values show every series' last
value in the range.

A dashboard that a pipeline's manifest made follows its stage. When the stage is run again (a
retry, or start on a control page), the dashboard's job is the new one. A dashboard made by
hand for a job stays on that job.

## Read next

- `quark dashboard create --help`, `quark metrics query --help`
- `quark explain dashboards`
