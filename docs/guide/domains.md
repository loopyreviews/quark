# Domains

A service or a control page is reached through Quark's gateway: at a private address, at a
public one under a domain connected to Quark, or at both. This page says how both are made and
where the domains come from.

## Two addresses

```sh
quark service url demo             # every URL, one per line
quark service url demo --public    # only the public one
```

- **The private URL** is on Quark's own gateway, reachable wherever the gateway is: inside your
  network, a VPN, the cluster. Its shape is set by whoever runs the server, usually
  `https://<name>-<owner>.apps.example.com`, or a port of the server's own host when there is no
  wildcard DNS (`http://quark.example.com:31007`). A server set up with neither gives no private
  URL: `quark version` shows what its gateway offers, and creating a service or a control that
  ends up without an address says so.
- **The public URL** is `<name>-<owner>.<domain>`, under the domain of an integration:
  `demo-ada.apps.example.com`. A service gets one with `--public`, which needs the
  `public_services` permission (`quark whoami` lists yours). `--hostname` picks a full hostname
  under the domain instead.

```sh
quark service expose demo --public
quark service expose demo --public --hostname demo.apps.example.com
quark service expose demo --private          # off its public hostname; the private URL stays
```

Who may open either address is the service's access: Quark sign-in, a password, or open to
anyone. See [who can open it](services.md#who-can-open-it).

## Integrations

An integration is a domain services can be published under. There are two kinds:

| kind | what Quark does |
|---|---|
| `cloudflare` | Holds an API token for a Cloudflare zone, and keeps the tunnel, its routes and the DNS records itself. |
| `domain` | Nothing outside: every name under the domain already reaches Quark's public gateway, through a tunnel or a proxy someone else keeps. Given the tunnel's token, Quark runs its connector. |

Either way the cluster never has to face the internet: traffic comes in through the tunnel.

An integration is the platform's, for everyone to publish under, or one person's own, for their
services alone. Admins connect the platform's (see
[administration](administration.md#public-services)); anyone with the `own_integrations`
permission may connect up to three of their own, the same way without `--platform`.

```sh
quark integration list                 # the domains you can publish under, and their state
quark integration get int-4kz7n2qf8m
quark integration check int-4kz7n2qf8m # test it again: token, zone, tunnel, and the route to Quark
```

`check` asks for a random name under the domain and expects Quark's own gateway to answer, so it
says when the wildcard record or the route is missing. An integration is `pending` while its
connector starts, then `ready`, or `error` with a message that says what is wrong.

The dashboard's **Integrations** page shows the same: each domain, its state, and the services
published through it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/integrations-dark.webp">
  <img alt="The integrations page: each domain, its state and what is published under it" src="../images/screens/integrations-light.webp">
</picture>

## When a public URL does not work

- **The service is not ready.** `quark service get demo` says why; the gateway answers only
  once a replica is.
- **The integration is not ready.** `quark integration check` tests it again and says what is
  missing.
- **The name is new.** A resolver that looked the name up before its DNS record existed keeps
  that answer for up to half an hour; it works from other places first.

## Read next

- [Services](services.md), [controls](controls.md)
- `quark service expose --help`, `quark integration --help`
