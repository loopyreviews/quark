# Administration

For admins: setting up Quark, the people who use it, their limits, the nodes, and public access.

## First setup

A new server has no users. Its setup token is printed in the server's log at first start (the
Helm chart also keeps it in the `quark-setup` secret). Create the first admin with the token and
a password in files, so neither lands in your shell history:

```sh
quark auth setup --server https://quark.example.com --username ada \
    --setup-token-file ./setup-token --password-file ./admin.password
```

## People

```sh
quark user create grace --email grace@example.com --role member   # prints an invite link, valid 7 days
quark user invite grace                                           # a new link; also resets a password
quark user update grace --role admin
quark user disable linus --yes                                    # signs out, stops their work
quark user enable linus
```

Roles: `admin` can do everything; `member` runs work within limits; `viewer` reads.

An admin can remove anyone's profile picture: on the person's page, or
`quark user avatar remove --user grace --yes`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/people-dark.webp">
  <img alt="The people page: everyone, their role, and what they used this week" src="../images/screens/people-light.webp">
</picture>

## Limits

Each role has a default policy; any user can carry overrides of single fields.

```sh
quark user policy get grace
quark user policy set grace --cu-weekly 1000 --max-gpu 2 --dry-run
quark user policy set grace --cu-weekly 1000 --max-gpu 2
quark user policy set grace --allow public-services
quark user policy set grace --inherit cu-weekly       # back to the role's default
```

Defaults for members: up to 8 cores, 16Gi and 1 GPU per worker, 8 workers, 24 hours per job,
priority up to `high`, 4 running jobs, 5 services, 500 CU a week and 1500 a month, 20Gi of
images, and no public services. `quark explain policy` lists every field.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/person-dark.webp">
  <img alt="One person's page: their role, limits, overrides and usage" src="../images/screens/person-light.webp">
</picture>

## Compute units and the queue

```sh
quark settings get
quark settings set cu.gpu=12 --dry-run          # a GPU-hour worth 12 CU instead of 10
quark settings set roles.member.cu_weekly=800
quark settings set queue.preemption=true        # urgent jobs may stop preemptible ones
```

See [compute units](compute-units.md) for how the weights turn into rates.

## Nodes

```sh
quark node list
quark node set worker-2 --pool gpu                          # pools: a policy can limit who uses them
quark node set worker-1 --reserve-cpu 2 --reserve-memory 4Gi
quark node set worker-3 --schedulable false                 # drain: running work stays
quark usage --nodes
quark usage --users
```

The reserve is what Quark keeps back on a node for the machine itself and for anything else
running there (1 core and 2Gi by default).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/nodes-dark.webp">
  <img alt="The nodes page: each node's pool, architecture and how full it is" src="../images/screens/nodes-light.webp">
</picture>

## Public services

A service is published on `<service>-<owner>.<domain>`, under a domain you connect. There are
two ways to connect one.

**Let Quark keep a Cloudflare tunnel.** Create a Cloudflare API token with **Account >
Cloudflare Tunnel > Edit**, **Zone > DNS > Edit** and **Zone > Zone > Read** for the zone, save
it to a file, and connect the zone for everyone:

```sh
quark integration cloudflare add --name main --account-id 0123abcd --zone example.com \
    --domain apps.example.com --platform --token-file ./cf.token
quark integration check int-4kz7n2qf8m
```

Quark makes the tunnel, one wildcard DNS record for the domain and the tunnel's routes, and
runs the tunnel's connector in the cluster.

**Bring a route you made yourself.** If you would rather not give Quark an API token, make the
route once by hand: a tunnel (or any proxy) that sends every name under the domain to Quark's
public gateway, and a wildcard DNS record for it. Then tell Quark the domain. With the tunnel's
token, Quark runs the connector for you; without it, you run it:

```sh
quark integration domain add --name main --domain apps.example.com --platform \
    --tunnel-token-file ./tunnel.token
quark integration check int-4kz7n2qf8m
```

`check` asks for a name under the domain from inside the cluster and expects Quark's own
gateway to answer, so it tells you when the wildcard record or the route is missing.

Delete the token file afterwards; Quark keeps a token encrypted and never shows it again.
Members also need the `public_services` permission to publish a service.

## Audit and housekeeping

```sh
quark audit --actor grace --since 2026-12-01T00:00:00Z
quark registry status
quark registry gc
```

## Read next

- `quark user --help`, `quark settings set --help`, `quark node set --help`
- `quark explain policy` (roles, permissions, limits and settings)
