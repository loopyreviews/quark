# Jobs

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

Volumes and secrets have [a page of their own](volumes-and-secrets.md). The order jobs start in,
priorities, dependencies and holds are [the queue](queue.md).

In the dashboard, **New job** (`c`) fills in the same spec in five steps: what runs, what it gets,
what it mounts, how it queues, and a review of all four before it is sent. The estimate beside
them changes as you type.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/job-new-dark.webp">
  <img alt="The second step of a new job, its resources, with the steps on the left and the estimate on the right" src="../images/screens/job-new-light.webp">
</picture>

## Use a GPU

`--gpu 1` gives a container one of a node's GPUs, on nodes that have GPUs to hand out:
`quark node list` shows them.

**A Mac's GPU is not one of them.** A container on a Mac runs in a Linux virtual machine, and
Metal does not exist there: PyTorch in a container finds no `mps` device, whatever the image.
Run the job with the native runtime instead, and leave `--gpu` out:

```sh
quark job submit --name train-mps --runtime native --cpu 4 --memory 8Gi --max-runtime 2h -- \
    /bin/sh -c 'python3 -m venv venv && venv/bin/pip install -q torch &&
      venv/bin/python -c "import torch; print(torch.backends.mps.is_available())"'
```

A native job is a process on the node itself:

- It needs the `native_runtime` permission, which an admin grants. It runs as the node's own
  user, with that user's files, so it is for people the platform trusts.
- It has no image and no volumes. It uses the programs the node has, so bring the rest along or
  install it as the job starts.
- The GPU is not counted. Two native jobs on one node share it, and neither is charged for it.
  Pin them apart with `--node`.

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

A job is named by its id or its name. A name that several of your jobs share is refused, with
their ids. A [pipeline's](pipelines.md) stage is `PIPELINE/STAGE`, as in
`quark job logs nightly/train`: its newest run.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/job-logs-dark.webp">
  <img alt="A running job's page, its log following the newest line" src="../images/screens/job-logs-light.webp">
</picture>

A waiting or failed job carries a reason that says why. [The queue](queue.md#why-a-job-waits)
lists them, with what to do about each.

```sh
quark job retry train                 # the same spec again, as a new job
quark job cancel train --yes          # stop it; what it used so far is charged
```

## Read next

- `quark job submit --help`, `quark estimate --help`, `quark job wait --help`
- [The queue](queue.md), [volumes and secrets](volumes-and-secrets.md), [compute units](compute-units.md)
- `quark explain job-spec`, `quark explain queue`, `quark explain compute-units`
