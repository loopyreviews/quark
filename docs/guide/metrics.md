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
`quark_pipeline` to every series. It also records each pod's CPU
(`pod_cpu_usage_seconds_total`) and memory (`pod_memory_working_set_bytes`), and the compute
units per hour you hold (`quark_owner_cu_rate`).

```sh
quark metrics query 'train_loss{quark_name="train"}'
quark metrics query 'rate(pod_cpu_usage_seconds_total{quark_pipeline="nightly"}[5m])' --since 2h
```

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
  - {title: Memory, query: 'pod_memory_working_set_bytes{quark_id="$job"}', unit: bytes}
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

## Read next

- `quark dashboard create --help`, `quark metrics query --help`
- `quark explain dashboards`
