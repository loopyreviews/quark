---
name: quark-images
description: Build container images for a Quark cluster and push them to Quark's registry. Use it to push an image, build for the nodes' architecture (arm64 or amd64), name and tag images, use images from other registries, keep or prune old tags, and fix an image_pull failure.
---

# Images on Quark

Quark has its own OCI registry. Repositories are `<username>/<name>`; you push to your own. In
a spec, `image: ada/train:1` means that repository in Quark's registry; anything with a
registry host in front (`docker.io/library/python:3.12`, `ghcr.io/org/app:1`) is pulled from
there instead. Read the `quark` skill first.

## Build for the nodes' architecture

```sh
quark node list --json      # .[].info.arch: arm64, amd64, or both
```

An image no node can run is refused before upload (exit 2). If your machine matches the nodes,
a plain build works; otherwise, or for both, build a multi-platform archive with buildx:

```sh
docker build -t train:1 .                                                     # same architecture
docker buildx build --platform linux/arm64,linux/amd64 -t train:1 \
    --output type=oci,dest=train.tar .                                        # any, or both
```

`podman save --format oci-archive` and OCI layout directories work too. If buildx refuses a
multi-platform OCI export with the default builder, make one that can:
`docker buildx create --name multi --driver docker-container --use`, then build again.

`quark image push` reads the nodes first to refuse an image none can run. If the nodes cannot be
read (`quark node list` fails), build for both architectures and push with `--force`, which skips
that check; say that you could not confirm the architecture.

## Push

```sh
quark image push ada/train:1 --docker train:1 --json     # a local Docker image
quark image push ada/train:1 --from train.tar --json     # an archive or OCI layout
```

No `docker login` and no daemon configuration: the command talks to the registry itself,
uploads only the layers the registry lacks, resumes an interrupted upload (run the same
command again) and verifies every digest. The JSON result has `reference`, `digest` and
`platforms`; use `reference` in specs.

- **Tags.** A new tag per build (`:1`, `:2`, or a git hash), never a moving `latest` for work
  you submit: a queued job keeps the tag it named, and a retry should run the same code.
- **Check.** `quark image tags ada/train --json`: each tag's digest, platforms, size and how many
  queued or running workloads use it.
- **docker push** works as well: `quark registry login` runs `docker login` with your token on
  stdin, then `docker push <push host>/ada/train:1`.
- **Other registries.** Public images need nothing (`image: docker.io/library/python:3.12-slim`).

## Space, retention, in use

Each member has a registry quota (`quark whoami --json` `.user.policy.registry_quota`).
A tag is **in use** while a queued or running workload names it; an in-use tag is never pruned
and cannot be deleted.

```sh
quark image list --json
quark image retention ada/train --keep-last 5 --keep-within 14d    # keep these, prune the rest
quark image delete ada/train:1 --yes                               # one tag; layers go at the next GC
```

Delete only images you pushed in this task, or that the person named.

## When a job fails with image_pull

The reference in the spec does not exist or no node can pull it. Compare
`quark job get JOB --json` `.image` with `quark image tags OWNER/NAME --json`, push the
missing tag, then `quark job retry JOB`. `quark explain images` is the reference.
