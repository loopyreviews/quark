# Controls

A control page is a small page with buttons that start, stop or restart chosen jobs and
services, and show their logs, for people who do not use the command. It lets them act on
exactly those workloads and nothing else. It is always behind Quark sign-in or a password, and
its buttons can do only what you allowed when you made it.

## Make one

```sh
quark control create --name demo --service demo --action start --action stop --action restart \
    --access password --password-secret demo-password --ttl 7d
quark control url demo
```

- `--job` and `--service` name what it acts on, by id or name: your own jobs and live services.
  Repeat them for several.
- `--action` limits what its buttons may do: `start`, `stop`, `restart` and `logs`. Without it,
  the page may do everything that applies to its targets.
- `--access quark` (the default) lets in signed-in Quark users: you, admins and anyone named
  with `--allow-user`. `--access password` lets in anyone with the password, which lives in one
  of your [secrets](volumes-and-secrets.md#secrets). A control page is never open to everyone.
- `--ttl` removes the page after that long. Without it, the page stays until you delete it.
- `--public` also publishes it on a public hostname, like a service; see [domains](domains.md).
  On a server without private addresses it is the only way to give the page a link, and
  `quark control create` says so when a page ends up without one.
- `--title` is the heading people see. It defaults to the name.

The same in a file, for `quark control create -f demo-control.yaml`:

```yaml
name: demo
title: Demo
services: [demo]
actions: [start, stop, restart, logs]
expose:
  access: {mode: password, secret: demo-password}
ttl: 7d
```

In the dashboard, **Controls** lists your pages with what each acts on, who may open it and
until when, and **New control** makes one.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/control-new-dark.webp">
  <img alt="A new control: its targets, actions and who can open it" src="../images/screens/control-new-light.webp">
</picture>

## What the buttons do

- **On a job**, stop cancels it and start submits it again as a new job, which takes the old
  one's place on the page: the run a button started is the one the page shows and can stop. A
  job run again another way (`quark job retry`, its pipeline applied again) takes its place too.
- **In a pipeline**, the stages that waited for a stopped job fail with it, and start brings them
  back after it. Start on a stage that had succeeded runs that stage alone: what came after it
  and succeeded stays as it is.
- **On a service**, stop and start keep its spec and address, and restart replaces its replicas.
- **Logs** shows the target's recent log lines.

The page shows each target's state and refreshes itself. A button acts as you, the page's owner:
what it starts is charged to you, and the audit log names the page and who pressed the button.

## In a pipeline

A manifest can carry its own control page, naming the manifest's jobs and services by name. It
follows its stages when they are run again. See [pipelines](pipelines.md) and the
[training pipeline example](../../examples/training-pipeline/README.md).

## Change and remove

```sh
quark control list
quark control get demo -o yaml
quark control delete demo --yes
```

A control page cannot be edited in place: delete it and create it again with the new spec.

## Read next

- `quark control create --help`
- `quark explain service-spec` (access modes), `quark explain manifest` (controls in a pipeline)
