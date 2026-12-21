# Dashboards

A dashboard is a page of charts about a target: a job, a service or a pipeline. In a chart's
query, `$job` and `$service` stand for the target's id and `$pipeline` for its name. The charts
read the [metrics](metrics.md) your work serves or pushes, and the figures Quark keeps about the
work itself.

## Make one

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

In the dashboard, **Dashboards** (`g d`) lists yours, then the built-in ones: your work, one
per job, service and pipeline, and the platform for admins. **Explore** runs a PromQL query over
a range and keeps it as a new dashboard; **New dashboard** builds one chart by chart, with a
preview of each as its query is typed.

## Read one

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/dashboard-dark.webp">
  <img alt="A training run's dashboard: loss per worker, accuracy, throughput and GPU memory" src="../images/screens/dashboard-light.webp">
</picture>

The page of a job's or a pipeline's dashboard opens on that work's own run: **Run**, beside the
ranges from 1h to 30d, is from its first start to its last end, and the page refreshes by
itself while the work runs. `quark dashboard url train --embed` gives the embedded Grafana view
instead, when the server runs Grafana. A `stat`, `gauge`, `bar` or `table` shows the latest values in the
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

- [Metrics](metrics.md): getting numbers out of your work, the labels, queries
- `quark dashboard create --help`, `quark explain dashboards`
