# Services and sharing them

A service keeps running and answers HTTP: a demo, an API, a notebook, a results page. Quark puts
it behind its gateway with a URL and decides who may open it.

## Start one

```sh
quark service create --name demo --image ada/demo:1 --port 8080 --cpu 500m --memory 512Mi \
    --ttl 2h --health-path /healthz --wait
quark service url demo
```

A service is **temporary** unless you say otherwise: it lives for its `--ttl` (one hour by
default) and is then removed, so a demo cannot run up a bill for weeks. Add time with
`quark service extend demo 4h`. A **persistent** service (`--persistent`) runs until you stop
or delete it; it needs the `persistent_services` permission.

`--health-path` is a path that answers 2xx once the app is ready; only ready replicas get
traffic. `--replicas 2` runs two copies, each charged its rate.

The same in a file (`quark explain service-spec` has every field):

```yaml
name: demo
image: ada/demo:1
port: 8080
resources: {cpu: 500m, memory: 512Mi}
ttl: 2h
health: {path: /healthz}
expose:
  access: {mode: quark, users: [grace, linus]}
```

## Who can open it

Every service has a private URL on Quark's gateway. `--public` also publishes it on a public
hostname, `<name>-<you>.<domain>`, through Cloudflare; that needs the `public_services`
permission and a Cloudflare integration (`quark integration list`).

| `--access` | who gets in |
|---|---|
| `quark` (default) | people signed in to Quark: you, admins, and anyone named with `--allow-user` |
| `password` | anyone with the password |
| `open` | anyone who can reach the URL; needs the `public_services` permission |

A password lives in one of your secrets, never on a command line or in a file you share. Put it
in a file only you can read, then:

```sh
quark secret set demo-password --from-file ~/.config/quark/demo.password
quark service expose demo --public --access password --password-secret demo-password
```

or give it on stdin, which stores it in the secret `demo-password` for you:

```sh
quark service expose demo --access password --password-stdin < ~/.config/quark/demo.password
```

To change the password, set the secret again and `quark service restart demo`.

## Control pages

A control page is a small page with buttons that start, stop or restart chosen jobs and
services, and show their logs, for people who do not use the command. It is always behind
Quark sign-in or a password, and its buttons can do only what you allowed when you made it.

```sh
quark control create --name demo --service demo --action start --action stop --action restart \
    --access password --password-secret demo-password --ttl 7d
quark control url demo
```

On a job, stop cancels it and start submits it again as a new job, which takes the old one's
place on the page: the run a button started is the one the page shows and can stop. A job run
again another way (`quark job retry`, its pipeline applied again) takes its place too. In a
pipeline, the stages that waited for a stopped job fail with it, and start brings them back
after it. On a service, stop and start keep its spec and address, and restart replaces its
replicas.

## Change and stop

```sh
quark service update demo --image ada/demo:2      # rolls the replicas
quark service scale demo 3
quark service stop demo                           # no replicas and no charge; spec and URL stay
quark service start demo
quark service delete demo --yes
```

`quark service logs demo --tail 100` and `quark service events demo` say what happened when a
service does not become ready.

## Read next

- `quark service create --help`, `quark service expose --help`, `quark control create --help`
- `quark explain service-spec` (fields and access modes)
