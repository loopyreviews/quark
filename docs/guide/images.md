# Images

Quark has its own image registry. Your repositories are `<your username>/<name>`, and in a spec
`image: ada/train:1` means that one. An image with a registry host in front
(`docker.io/library/python:3.12-slim`, `ghcr.io/org/app:1`) is pulled from that registry.

## Build for the cluster

Images must match the architecture of the cluster's nodes:

```sh
quark node list          # the ARCH column: arm64, amd64, or both
```

On a machine of the same architecture a plain `docker build` is enough. Otherwise build for the
nodes, or for both at once, into an archive:

```sh
docker buildx build --platform linux/arm64,linux/amd64 -t train:1 --output type=oci,dest=train.tar .
```

## Push

```sh
quark image push ada/train:1 --docker train:1        # a local Docker image
quark image push ada/train:1 --from train.tar        # an archive, or an OCI layout directory
```

The command speaks the registry protocol itself: no `docker login`, no daemon settings. It
uploads only the layers the registry does not have yet, picks up where it left off if the
upload is interrupted, and refuses an image that no node could run. Prefer `docker push`?
`quark registry login` logs Docker in with your token.

Give each build its own tag (`:1`, `:2`, a commit hash) rather than reusing `latest`, so a queued
job and its retries run exactly the code you submitted.

## Keep the registry tidy

```sh
quark image list
quark image tags ada/train                       # digests, platforms, size, and what uses each tag
quark image retention ada/train --keep-last 5 --keep-within 14d
quark image delete ada/train:1 --yes
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/images-dark.webp">
  <img alt="The images page: your repositories, their tags, sizes and what uses them" src="../images/screens/images-light.webp">
</picture>

A tag that a queued or running workload uses is "in use": retention never removes it and it
cannot be deleted. Your images count towards a registry quota (`quark whoami`).

## Read next

- `quark image push --help`, `quark image retention --help`
- `quark explain images`
