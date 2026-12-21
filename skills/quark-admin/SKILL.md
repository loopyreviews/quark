---
name: quark-admin
description: Administer a Quark platform as an admin. Use it for first setup, inviting and managing users, roles and per-user policy overrides, weekly and monthly compute-unit (CU) limits, the CU weights, queue settings, node pools and reserves, draining a node, connecting Cloudflare for public services, email for invites and password resets (SES or SMTP), reading the audit log, and registry garbage collection.
---

# Administering Quark

These commands need the `admin` role (and a token with the `admin` scope where noted). Check
with `quark whoami --json` (`.user.role`). Read the `quark` skill first. Change only what the
person asked for, and preview with `--dry-run` where the command has it.

## First setup

A fresh server has no users. The setup token is in the server's log at first start, or in the
`quark-setup` secret of the Helm chart. Neither it nor the password goes on a command line:

```sh
quark auth setup --server https://quark.example.com --username ada \
    --setup-token-file ./setup-token --password-file ./admin.password
quark doctor --json
```

## Users and roles

Roles: `admin` (everything), `member` (submits work within limits), `viewer` (reads only).

```sh
quark user create grace --email grace@example.com --role member --json  # .invite_url: valid 7 days
quark user invite grace --json          # .url: a fresh link (also resets a forgotten password)
quark user invite grace --no-email      # the link only, even when the server sends email
quark user list --json
quark user update grace --role admin
quark user disable linus --yes          # signs out everywhere, stops their work; enable undoes it
quark user delete linus --yes           # refused while they have unfinished work, unless --force
```

Send the invite link to the person it is for; it is a credential. When the server sends email,
`.invite_email.status` (create) or `.email.status` (invite) is `sent`, `failed` (with `.error`,
the mail server's answer), `off`, `no_address` or `skipped`; on anything but `sent`, pass the
link on yourself.

Profile pictures: anyone sets or removes their own; an admin can remove anyone's.

```sh
quark user avatar set ./picture.png      # PNG, JPEG or WebP, at most 512 KiB; checked before sending
quark user avatar remove --user grace --yes   # an admin removing someone else's
quark user get grace --json              # .avatar_url is present only when they have one
```

## Policy: permissions and limits

Each role has a default policy in the settings; a user can carry overrides of single fields.

```sh
quark user policy get grace --json                      # effective policy, overridden fields marked
quark user policy set grace --cu-weekly 1000 --cu-monthly 3000 --dry-run --json
quark user policy set grace --max-priority urgent --max-gpu 2
quark user policy set grace --allow public-services --deny native-runtime
quark user policy set grace --unlimited cu-monthly      # lift a limit
quark user policy set grace --inherit max-cpu           # back to the role default
```

Member defaults: up to 8 CPU, 16Gi and 1 GPU per worker, 8 workers, 24h runtime, priority up
to `high`, 4 running jobs, 5 services, 500 CU a week and 1500 a month, 20Gi of images; no public
services. `quark explain policy` lists every field.

## Compute units and the queue

```sh
quark settings get --json
quark settings set cu.gpu=12 --dry-run --json           # a GPU-hour is worth 12 CU
quark settings set roles.member.cu_weekly=800           # every member without an override
quark settings set queue.backfill=true queue.preemption=false
quark settings set defaults.job_max_runtime=4h defaults.service_ttl=1h
```

By default a workload's rate is the largest of cores x 1, GiB x 0.5 and GPUs x 10 per hour
(`cu.mode: max`). Raising a weight makes that resource dearer for everyone from the next
admission on. `quark explain settings` lists every path.

## Nodes, pools and reserves

```sh
quark node list --json                                  # pool, state, arch, free, rate
quark node set worker-2 --pool gpu                      # pools: policy `pools` limits who may use them
quark node set worker-1 --reserve-cpu 2 --reserve-memory 4Gi   # held back from Quark on that node
quark node set worker-3 --schedulable false             # drain: running work stays, nothing new
quark capacity --json
quark usage --users --json
quark usage --nodes --json
```

## Domains, for public services

A public service gets `<service>-<owner>.<domain>` under a connected domain
(`quark integration list --json`). Connect one in either way; a token goes in through a file or
stdin, never the command line:

```sh
# Quark keeps a Cloudflare tunnel, its routes and its DNS records. The API token needs
# Account > Cloudflare Tunnel > Edit, Zone > DNS > Edit and Zone > Zone > Read, nothing more.
quark integration cloudflare add --name main --account-id 0123abcd --zone example.com \
    --domain apps.example.com --platform --token-file ./cf.token --json

# The route was made outside Quark: a wildcard for the domain already leads to Quark's public
# gateway. With the tunnel's token Quark runs the tunnel's connector; leave it out otherwise.
quark integration domain add --name main --domain apps.example.com --platform \
    --tunnel-token-file ./tunnel.token --json

quark integration check int-4kz7n2qf8m --json            # exit 1 with the reason if it does not work
```

`--platform` makes it available to everyone; members also need the `public_services`
permission to publish. Delete the token file after adding it. Never make or change DNS records
or tunnels yourself unless the person asked for exactly that.

## Email

Email mails invites, password-reset links and links that confirm a new address. It is set in
the server's environment (`QUARK_MAIL_*`: then read-only here) or by an admin:

```sh
quark settings email --json             # .source (environment, settings or off), .provider, .from
quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1 \
    --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ./ses-secret-access-key
quark settings email set smtp --from noreply@example.com --host smtp.example.com \
    --username quark --password-file ./smtp.password
quark settings email test               # to your own address; exit 4 with the server's answer
quark settings email off --yes
```

Secrets come from a file, `--secret-env`/`--password-env`, or stdin, never the command line;
leaving one out keeps the saved one. Ask the person for the file; never invent keys. For SES,
`docs/guide/administration.md` walks through verifying the domain and an IAM user allowed only
`ses:SendRawEmail` on it. `quark explain email` has the rest.

## Audit and the registry

```sh
quark audit --actor grace --since 2026-12-01T00:00:00Z --limit 50 --json
quark registry status --json
quark registry gc --json                # retention rules, then unreferenced layers
```

Every write is in the audit log with its actor and, when an agent made it, the agent's name.
