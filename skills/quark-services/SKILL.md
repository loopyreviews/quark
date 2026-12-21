---
name: quark-services
description: Run and share HTTP services on Quark. Use it to serve, deploy, host or demo something with a URL, expose or share it privately, publicly or behind a password, make it temporary or persistent, scale, update, extend, stop or delete it, and to create control pages that let someone stop, start or restart chosen jobs and services. Says what to send the person at the end.
---

# Services and control pages on Quark

A service keeps running and answers HTTP behind Quark's gateway. It is charged its rate for
every hour its replicas run. Read the `quark` skill first.

## Temporary or persistent

- **Temporary** (the default): it has a `ttl` (platform default 1h, at most the policy's
  `max_temporary_ttl`) and is removed when that runs out. The right choice for a demo, a
  notebook, a results page: it cannot be forgotten and cost money for weeks.
- **Persistent** (`--persistent`): runs until stopped or deleted; needs the
  `persistent_services` permission. Only when the person asks for something that stays up. Its
  estimate quotes the cost to the end of the month.

```sh
quark service create --name demo --image ada/demo:1 --port 8080 --cpu 500m --memory 512Mi \
    --ttl 2h --health-path /healthz --dry-run --json      # rate and max_cost; nothing created
quark service create --name demo --image ada/demo:1 --port 8080 --cpu 500m --memory 512Mi \
    --ttl 2h --health-path /healthz --idempotency-key demo-2026-12-20 --wait --timeout 10m --json
quark service create -f service.yaml --wait --timeout 10m --json   # spec fields: quark explain service-spec
```

- `--port` is the port the container listens on. `--health-path` should answer 2xx once the
  app is ready; traffic only reaches ready replicas.
- `--replicas N` runs N copies (each charged); `quark service scale demo 2`.
- `--wait` exits 0 when every replica is ready, 1 if it failed. On 1, read
  `quark service logs demo --tail 100` and `quark service events demo`.

## Who can open it

Check `quark version --json` first. Under `.server.gateway`, a `private_url` pattern or a free
port in `ports` gives services and controls a private address. Check `.urls` after creation.
If the person asks for a link others can open, use `--public` (`expose.public: true`) with
password access. This needs `.user.policy.public_services` in `quark whoami --json` and a
ready domain in `.server.gateway.public_domains`. Without a private address, publishing is
the only way to get a link. Never publish unless the person asked to share. If neither is
possible, tell them there is no link and ask for a private gateway address.

| access | who gets in | when |
|---|---|---|
| `quark` (default) | signed-in Quark users: you, admins, `--allow-user grace` | colleagues on the platform |
| `password` | anyone with the password kept in one of your secrets | people without a Quark account |
| `open` | anyone who can reach the URL | only when asked; needs `public_services` |

## Passwords never touch a command line or your output

Generate the password into a file only the person can read, store it as a secret from that
file, and tell the person the file's path:

```sh
mkdir -p ~/.config/quark && (umask 077; openssl rand -base64 18 > ~/.config/quark/demo.password)
quark secret set demo-password --from-file ~/.config/quark/demo.password
quark service expose demo --access password --password-secret demo-password --json
```

For requested sharing, add `--public` to that expose command. If the person wants to choose
the password, they run `quark secret set demo-password` at their own terminal and type it
there, out of your sight. `quark service expose demo --access password
--password-stdin` also takes it on stdin and stores it in `demo-password`. Never `cat` the file,
`echo` the password or put it in a manifest. To change it, set the secret again and
`quark service restart demo`.

## Control pages: buttons for people without the command

A control is a small page on the gateway that can `start`, `stop`, `restart` and show `logs` of
chosen jobs and services, and nothing else. On a job, stop cancels it (it gets SIGTERM and
should checkpoint) and start submits it again as a new job; on a service, stop and start keep
its spec and address, restart replaces its replicas. Restart applies to services only. A control
is always behind `quark` or `password` access and costs nothing.

A control follows its jobs: one that is run again (start on the page, `quark job retry`, its
pipeline applied again) is a new job with a new id, and the page shows and stops that one.
`quark control get demo-control --json` lists current ids in `.spec.jobs` and `.spec.services`.
After Stop or failure, Start submits that stage again and brings back stages that failed
waiting for it or still need its success. Held and cancelled stages stay put, as do stages
blocked by another failure. After success, Start runs that stage alone. A successful
evaluation stays as it was. To run it again, retry it directly with
`quark job retry moons/evaluate`. A stage still blocked on an older failed run can also return.

For an existing service `demo` and stage `moons/train`, use a distinct name for the page
so their hostnames differ. Add `--public` to the create command only for requested sharing.

```sh
quark control create --name demo-control --service demo --job moons/train --action start --action stop \
    --action restart --action logs --access password --password-secret demo-password --ttl 1d \
    --idempotency-key demo-control-2026-12-20 --json
quark control url demo-control
```

Grant only the actions the person asked for; `--ttl` removes the page after that long. In a
manifest it is `controls: [{name, jobs, services, actions, expose: {access: {mode: password,
secret: NAME}}, ttl}]`.

## Change, extend, stop

```sh
quark service update demo --image ada/demo:2 --dry-run --json   # new image, resources or env roll the replicas
quark service extend demo 4h        # add 4h to the lifetime, within max_temporary_ttl
quark service stop demo             # replicas and charge stop; spec and URL stay
quark service start demo            # back, with a fresh lifetime if temporary
quark service delete demo --yes     # gone, with its URL; its volumes stay
```

A service in state `suspended` was stopped because its owner ran out of CU; it comes back when
the window rolls over. `expired` means its ttl ran out.

## What to send the person

- The URL: `quark service url demo` (one per line; `--public` or `--private` to pick).
- Who can open it, and for a password where the password file is.
- For a temporary service, when it expires (`.expires_at` in `quark service get demo --json`)
  and `quark service extend demo 4h` to keep it.
- Its rate in CU per hour and the most it can cost (the dry run's `max_cost`).
- The control page URL if you made one, and how to stop it all: `quark service stop demo`.
