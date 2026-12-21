# Volumes and secrets

Two things outlive the work that uses them: volumes keep data between jobs, and secrets keep
tokens and passwords out of specs and command lines. Both are yours alone, by name.

## Volumes

A volume is a named disk. It is made the first time a job or service mounts a name you have not
used yet, at the size that mount asks for, and it stays when the work ends, until you delete it.

```sh
quark job submit --name prepare --image ada/etl:4 --cpu 2 --memory 4Gi --max-runtime 30m \
    --volume data:/data:20Gi -- python prepare.py --out /data
quark job submit --name train --image ada/train:1 --cpu 4 --memory 8Gi --max-runtime 2h \
    --volume data:/data:ro --after prepare -- python train.py --data /data
```

`--volume NAME:/path[:SIZE][:ro]` mounts it: a size makes it at that size if it does not exist
yet (and is ignored afterwards), `:ro` mounts it read-only. In a spec file:

```yaml fragment
volumes:
  - {name: data, path: /data, size: 20Gi}
  - {name: cache, path: /cache, read_only: true}
```

- **It lives on one node.** A volume's data stays on the node where it was first used, and
  everything that mounts it later runs there. Stages of a [pipeline](pipelines.md) that share a
  volume therefore all run on that node.
- **Write checkpoints to it.** A job that is retried or preempted starts again with
  `QUARK_ATTEMPT` one higher; with its checkpoints on a volume it can carry on from the last one.
- **Deleting it deletes the data**, and is refused while anything mounts it.

In the dashboard, the **Storage** step of **New job** draws your volumes as blocks, each as wide
as its size, in a row for the node it lives on. Press a block to mount it and say where; **New
volume** names and sizes one for the job to make. Once a volume that lives on a node is mounted,
the blocks on other nodes can't be picked, because the job runs where its volumes are.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/job-storage-dark.webp">
  <img alt="The storage step of a new job: volumes drawn as blocks by node, one mounted, and a new volume named and sized under them" src="../images/screens/job-storage-light.webp">
</picture>

```sh
quark volume list              # each volume's size, node and what uses it
quark volume delete data --yes
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/volumes-dark.webp">
  <img alt="The volumes page: each volume's size, node and what mounts it" src="../images/screens/volumes-light.webp">
</picture>

## Secrets

A secret is a value your work gets as an environment variable: an API token, a password, a key.
You set it once and it is never shown again, by the command, the dashboard or the API.

```sh
quark secret set hf-token --from-file ~/.config/quark/hf.token
printf '%s' "$HF_TOKEN" | quark secret set hf-token
quark secret set api-key --from-env API_KEY
```

The value comes from stdin, a file or an environment variable, never from the command line,
where it would land in your shell history. A trailing newline is dropped unless you add
`--keep-newline`. Setting a secret again replaces its value; work that already runs keeps the old
one until it starts again.

Hand it to a job or service with `--secret NAME`, which sets the variable `NAME` in upper snake
case (`hf-token` becomes `HF_TOKEN`), or `--secret NAME:VAR` for another name:

```sh
quark job submit --name train --image ada/train:1 --cpu 4 --memory 8Gi --max-runtime 2h \
    --secret hf-token --secret wandb-key:WANDB_API_KEY -- python train.py
```

```yaml fragment
secrets:
  - {name: hf-token}
  - {name: wandb-key, env: WANDB_API_KEY}
```

A service's password and a control page's password are secrets too: `--password-secret NAME`
(see [services](services.md#who-can-open-it)).

```sh
quark secret list              # names only, and what uses each
quark secret delete hf-token --yes
```

Deleting a secret is refused while unfinished work uses it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/secrets-dark.webp">
  <img alt="The secrets page: names, when each was set and what uses it" src="../images/screens/secrets-light.webp">
</picture>

## Read next

- `quark volume --help`, `quark secret set --help`
- `quark explain job-spec` (the `volumes` and `secrets` fields)
