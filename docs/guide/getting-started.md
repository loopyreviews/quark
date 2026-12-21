# Getting started

## Install the command

Download the `quark` binary for your platform from your Quark server's dashboard (or build it
with `cargo build --release -p quark-cli`) and put it on your `PATH`. Check it:

```sh
quark version --client
```

## Sign in

```sh
quark auth login --server https://quark.example.com
```

This opens your browser, shows a short code, and saves a token once you confirm it. The token
is kept in a file only you can read; `quark auth status` shows which server and user you are
on. Several servers? Each is a context: `quark context list`, `quark context use staging`.

Then let the command check everything:

```sh
quark doctor
quark whoami
```

`quark whoami` shows your role, your limits and the compute units you have used this week and
this month.

### Your picture

Set a profile picture on the dashboard's Account page: choose a file, drag and zoom it under the
circle, save. From the command line, give a PNG, JPEG or WebP file of at most 512 KiB, already
square:

```sh
quark user avatar set ./me.png
quark user avatar remove --yes
```

It shows wherever you do: the people list, the queue, your jobs and services, the audit log.

## Your first job

Run a public image, on one core, for at most ten minutes:

```sh
quark estimate --name hello --image docker.io/library/python:3.12-slim --cpu 1 --memory 512Mi \
    --max-runtime 10m
quark job submit --name hello --image docker.io/library/python:3.12-slim --cpu 1 \
    --memory 512Mi --max-runtime 10m --wait -- python -c 'print("hello from Quark")'
quark job logs hello
```

The estimate says what the job would cost (here 1 CU per hour, so at most 0.17 CU) and when it
would start. `--wait` waits for the job to finish and exits non-zero if it failed. `quark jobs`
lists your jobs, `quark queue` shows what is running and what waits.

## Let a coding agent drive it

```sh
quark skills install
```

installs the Quark skills into Claude Code, Codex and Muse, wherever they are found on this
machine. Your agent then knows how to size, estimate, submit and share work on Quark, and how
to stay inside your limits.

## Read next

- `quark --help`, `quark auth login --help`
- `quark explain environment` (contexts, variables, the configuration file)
- `quark explain workflows` (worked examples)
