# A sweep

[sweep.yaml](sweep.yaml) prepares the data once, then trains four variants of the
[training example](../training-pipeline/) with different learning rates and widths. Each
training writes its own checkpoints, so any of them can be stopped and resumed alone.

```sh
quark apply -f sweep.yaml --dry-run          # four trainings at 2 CU/h for at most 10m: 1.33 CU, plus prepare
quark apply -f sweep.yaml
quark queue                                  # the order, and why each waits
quark pipeline get moons-sweep
quark dashboard url moons-sweep
```

The five jobs share the volume `moons-sweep`, which lives on one node once created, so they all
run there. With 2 cores each the four trainings fit at once on a 10-core node with 1 core
reserved; on a busier node they wait, and the queue decides who goes first: `lr-high` (high
priority) first, `lr-low` (low) last, and within one priority the first submitted.

To compare the results: `quark metrics query 'train_loss{quark_pipeline="moons-sweep"}'` gives
each training's latest loss, labelled with `quark_name`.

## Read next

- `quark explain queue`, `quark explain manifest`
- `quark pipeline --help`
