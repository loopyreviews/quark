# The queue and priorities

Every job waits in one queue. It starts when a node has room for it, your limits allow it, and
nothing that should go first is still waiting. The queue says, for every job, why it waits and
where it stands.

## Read the queue

```sh
quark queue                 # what runs, then what waits, in the order it will start
quark queue --pool gpu      # only one pool of nodes
quark job get train         # one job: its state, reason, place in the queue, cost so far
```

The dashboard's **Queue** page (`g q`) shows the same: everyone's running jobs, then everything
waiting in start order. Your own rows are marked, and it updates as jobs start and end.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/queue-dark.webp">
  <img alt="The queue: running jobs, then waiting jobs in start order" src="../images/screens/queue-light.webp">
</picture>

## Priorities

The queue runs higher priorities first, and within one priority the earliest submitted first.

| priority | for |
|---|---|
| `low` | sweeps and anything that can wait |
| `normal` | the default |
| `high` | work someone is waiting for; members may use it |
| `urgent` | emergencies, if your policy allows; with preemption on it may stop `preemptible` jobs |

```sh
quark job submit --name sweep-3 --image ada/train:1 --cpu 2 --memory 4Gi --max-runtime 1h \
    --priority low -- python train.py --lr 0.003
quark job priority sweep-3 high       # only while queued; checked against your policy
```

An `urgent` job may stop a running job that was submitted with `--preemptible`, when the admins
have turned preemption on. The stopped job goes back in the queue and starts over, with
`QUARK_ATTEMPT` one higher, so a job that writes checkpoints can resume from the last one.

## Dependencies and holds

```sh
quark job submit --name eval --image ada/train:1 --cpu 1 --memory 2Gi --after train -- python eval.py
quark job hold eval                   # keep it from starting
quark job release eval
```

`--after` waits until the named jobs succeeded; `--after-policy finished` waits only until they
ended, however they ended. If a job it waits on fails, the waiting job fails too, with reason
`dependency_failed`. Several jobs that wait for each other are easier to write as a
[pipeline](pipelines.md).

## Why a job waits

`quark job get` and `quark queue` give every queued or ended job a reason.

| reason | what it means | what to do |
|---|---|---|
| `pending` | Just submitted. | Wait. |
| `capacity` | No node has room now. | Wait, or ask for less: `quark estimate` with `--compare` tries other shapes. |
| `quota` | It would pass your weekly or monthly limit. | Ask for less runtime, wait for the window to roll over, or ask an admin. See [compute units](compute-units.md#weekly-and-monthly-limits). |
| `behind` | Jobs ahead need the same room and it may not jump them. | Wait, or raise its priority. |
| `dependency` | Jobs in `after` have not finished. | Wait. |
| `concurrency` | You run as many jobs as your policy allows. | Wait, or cancel one. |
| `held` | Held. | `quark job release` it. |
| `preempted` | An urgent job displaced it; it is queued again. | Resume from a checkpoint when it restarts. |
| `node_lost` | Its node went away; it is queued again. | Wait. |
| `unschedulable` | No node can ever run it: too big, a missing pool or GPU. | Change the spec. |

## Why a job failed

| reason | what to do |
|---|---|
| `exit_code` | A worker exited non-zero. Read `quark job logs`, then `quark job retry`. |
| `out_of_memory` | A worker used more memory than it asked for. Ask for more `--memory`. |
| `image_pull` | The image could not be pulled. Check the reference with `quark image tags`. |
| `dependency_failed` | A job it waited on did not succeed. In a pipeline, retrying that job runs this one again after it. |
| `deadline` | It ran past `max_runtime`. Raise `--max-runtime` if your policy allows. |
| `cancelled` | Someone cancelled it. |
| `cluster_error` | The cluster refused or lost it. Retry; tell an admin if it repeats. |

`quark job events train` shows what happened to a job, with timestamps.

## Read next

- `quark queue --help`, `quark job priority --help`, `quark job hold --help`
- `quark explain queue`
