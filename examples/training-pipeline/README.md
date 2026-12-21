# A training pipeline at high priority

Three jobs and three extras, in [pipeline.yaml](pipeline.yaml):

- **prepare** writes a dataset (two interleaved half-moons, with noise) to the volume `moons`;
- **train**, after prepare, fits a small neural network on 4 cores, writes a checkpoint every 25
  steps to the volume and pushes its loss, accuracy, learning rate and throughput to Quark;
- **evaluate**, after train, scores the final checkpoint on held-out data and fails below
  `MIN_ACCURACY`;
- a **dashboard** of the run;
- **moons-status**, a small status page read from the volume;
- a **control page** behind a password, with buttons to stop, start and restart training and the
  status page, and to read their logs.

The program, [train.py](train.py), is plain Python with no dependencies. Stopped at any point
(cancelled, preempted, a lost node, the stop button), it writes a checkpoint, and the next attempt
resumes from it with exactly the same batches, so a resumed run ends where an uninterrupted one
would. [quarkmetrics.py](quarkmetrics.py) is the push code, about 60 lines, to copy into your own
work.

## Sized for three 10-core, 16 GiB arm64 nodes

With the default weights a worker's rate is the larger of its cores × 1 and its GiB × 0.5 per
hour.

| | resources | rate | held to | most it can cost |
|---|---|---|---|---|
| prepare | 1 core, 512Mi | 1 CU/h | 10m | 0.17 CU |
| train | 4 cores, 2Gi | 4 CU/h | 10m | 0.67 CU per attempt |
| evaluate | 1 core, 512Mi | 1 CU/h | 10m | 0.17 CU |
| moons-status | 0.25 core, 256Mi | 0.25 CU/h | 4h | 1 CU |

The worst case is 2 CU, or 3.3 CU if training failed and used both of its retries to the limit
(an estimate prices one attempt). 3000 steps on 4 cores take about a minute (35 seconds on a recent laptop), so a real run
uses about 0.1 CU for the jobs, plus the status page's time. `max_runtime` is 10 minutes, ten
times the run, because a cold start pulls the image and cluster cores may be slower than a
laptop's; at 4 CU/h the headroom costs nothing unless it is used.

Why 4 cores: measured on 400 steps, 4 processes run 3.5 times as fast as 1 for 13% more
core-seconds, while 8 run 5.4 times as fast for 50% more. Four is the knee: past it each extra
core buys less time than it costs. A node keeps 1 core and 2Gi back by default, so train fits
on any node with room for 4 more cores.

The command prices the alternatives side by side (it takes the job's flags, name and image
included):

```sh
quark estimate --name train --image ada/moons:1 --cpu 4 --memory 2Gi --max-runtime 10m \
    --compare cpu=2,memory=1Gi --compare cpu=8,memory=4Gi
```

## Build and push the image

The nodes are arm64. On an arm64 machine:

```sh
docker build -t moons:1 .
quark image push ada/moons:1 --docker moons:1
```

Elsewhere, build for the nodes into an archive and push that:

```sh
docker buildx build --platform linux/arm64 -t moons:1 --output type=oci,dest=moons.tar .
quark image push ada/moons:1 --from moons.tar
```

## The control page's password

The password lives in the secret `moons-control-password`. Make one in a file only you can read
and store it; it never appears on a command line or in the manifest:

```sh
umask 077; mkdir -p ~/.config/quark
openssl rand -base64 18 > ~/.config/quark/moons-control.password
quark secret set moons-control-password --from-file ~/.config/quark/moons-control.password
```

## Estimate, dry run, apply

```sh
quark whoami                                  # your priority limit and what remains this week
quark apply -f pipeline.yaml --dry-run        # the plan: each item's estimate and the worst case
quark apply -f pipeline.yaml --idempotency-key moons-1
```

The dry run fails with exit 3 and names the field if anything breaks your policy (a priority
above your `max_priority`, for one), and with exit 2 if something cannot fit on any node.

## Watch it

```sh
quark pipeline get moons                      # every job and service and its state
quark queue                                   # where the jobs wait, and why
quark job logs train --follow
quark dashboard url moons
quark control url moons
quark service url moons-status
quark pipeline wait moons --timeout 1h        # exit 0 once evaluate succeeded, 1 if anything failed
```

Pressing stop on the control page cancels train; it writes a checkpoint as it stops. Start
submits it again, and it carries on from that checkpoint.

## What to send

Send the dashboard and control page links, and the password through a channel you would trust
with it (not in the same message as the link). Say what it cost so far (`quark usage --json`) and
what it could still cost. The status page link is for people who can sign in to Quark.

## Try it locally

```sh
docker build -t moons:1 .
mkdir -p /tmp/moons
docker run --rm -v /tmp/moons:/data moons:1 prepare
docker run --rm -v /tmp/moons:/data -e STEPS=600 moons:1 train      # Ctrl-C, then run again: it resumes
docker run --rm -v /tmp/moons:/data moons:1 evaluate
```

Without `QUARK_METRICS_URL` the metrics are not pushed.

## Read next

- `quark explain manifest`, `quark explain dashboards`, `quark explain compute-units`
- `quark apply --help`, `quark control create --help`
