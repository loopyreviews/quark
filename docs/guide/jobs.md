# Jobs and the queue

A job is work that runs to completion: a training run, a batch export, a test suite. It waits
in the queue, starts when a node has room and your limits allow, and is charged for the
resources it holds while it runs.

## Size it

Ask for what the program uses. Look at what the cluster has first:

```sh
quark capacity          # free resources, and the largest single worker that fits now
quark node list         # each node's pool, architecture, free CPU, memory and GPUs
```

Then compare a few shapes. The estimate gives each one's rate, the most it can cost, whether it
fits now and when it should start:

```sh
quark estimate --name train --image ada/train:1 --cpu 4 --memory 8Gi --max-runtime 2h \
    --compare cpu=2,memory=4Gi --compare cpu=8,memory=16Gi
```

- Memory up to twice the cores in GiB costs nothing extra (see [compute units](compute-units.md)).
- A program that runs in one process uses one core, whatever you ask for.
- `--max-runtime` should be comfortably above the expected run: the job is stopped there, and
  it is what the job reserves from your limits while it runs.

## Submit

```sh
quark job submit --name train --image ada/train:1 --cpu 4 --memory 8Gi --max-runtime 2h \
    --volume data:/data:20Gi --secret hf-token -- python train.py --epochs 10
```

Or keep the spec in a file and submit that (`quark explain job-spec` lists every field):

```yaml
name: train
image: ada/train:1
command: [python, train.py]
args: [--epochs, "10"]
resources: {cpu: "4", memory: 8Gi}
max_runtime: 2h
retries: 2
volumes: [{name: data, path: /data, size: 20Gi}]
secrets: [{name: hf-token, env: HF_TOKEN}]
```

```sh
quark job submit -f train.yaml --dry-run    # the estimate; nothing is created
quark job submit -f train.yaml
```

- **Volumes** keep data between jobs: created the first time a spec mounts them, kept until
  you delete them (`quark volume list`). Write checkpoints there.
- **Secrets** are set once, from stdin or a file, and never shown again:
  `quark secret set hf-token --from-file token.txt`.
- **Retries** re-run a failed attempt. `QUARK_ATTEMPT` tells your program it is running
  again, so it can resume from its last checkpoint.
- **Workers**: `--workers 4` runs four identical pods, told apart by `QUARK_WORKER_INDEX`.

## Priorities, dependencies and holds

The queue runs higher priorities first, and within one priority the earliest submitted first.

| priority | for |
|---|---|
| `low` | sweeps and anything that can wait |
| `normal` | the default |
| `high` | work someone is waiting for; members may use it |
| `urgent` | emergencies, if your policy allows; with preemption on it may stop `preemptible` jobs |

```sh
quark job submit --name eval --image ada/train:1 --cpu 1 --memory 2Gi --after train -- python eval.py
quark job priority eval high          # only while queued
quark job hold eval                   # keep it from starting
quark job release eval
```

`--after` waits until the named jobs succeeded; `--after-policy finished` waits only until they
ended, however they ended.

## Watch it

```sh
quark queue                           # what runs, what waits and why, in start order
quark job get train                   # state, reason, place in the queue, cost so far
quark job logs train --follow         # from its first line to its last, retries included
quark job wait train --timeout 3h     # exit 0 succeeded, 1 failed, 9 still running
```

`--follow` can be asked before the job has started: it waits in the queue with the job, and
prints the log from its first line. `quark job submit -f train.yaml --follow` does the same in
one step and exits with the job's outcome. Logs are kept after a job ends, so
`quark job logs train` reads them later.

When a job waits, its reason says why: `capacity` (no room yet), `quota` (it would pass your
limit), `behind` (jobs ahead go first), `dependency`, `concurrency`, `held`. When it fails:
`exit_code`, `out_of_memory`, `image_pull`, `deadline` and so on. `quark explain queue` says
what to do about each.

```sh
quark job retry train                 # the same spec again, as a new job
quark job cancel train --yes          # stop it; what it used so far is charged
```

## Read next

- `quark job submit --help`, `quark estimate --help`, `quark job wait --help`
- `quark explain job-spec`, `quark explain queue`, `quark explain compute-units`
