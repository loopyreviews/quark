# A small service

[app.py](app.py) answers `/` with a JSON greeting, `/healthz` for readiness and `/metrics` with
its request counts, in plain Python.

## Build and push

```sh
docker build -t hello:1 .
quark image push ada/hello:1 --docker hello:1
```

(For nodes of another architecture, see [images](../../docs/guide/images.md).)

## Temporary, for an hour

[service.yaml](service.yaml) is removed by Quark after its `ttl` of one hour. It is reachable by
you and admins, signed in to Quark.

```sh
quark service create -f service.yaml --dry-run       # rate 0.5 CU/h, at most 0.5 CU
quark service create -f service.yaml --wait
quark service url hello
quark service extend hello 2h                        # more time
```

## Persistent and public, behind a password

[service-persistent.yaml](service-persistent.yaml) runs two replicas until you stop it, on a
public hostname, open to anyone with the password. It needs the `persistent_services` and
`public_services` permissions and a Cloudflare integration: `quark whoami` and
`quark integration list` say whether you have them.

```sh
umask 077; mkdir -p ~/.config/quark
openssl rand -base64 18 > ~/.config/quark/hello.password
quark secret set hello-password --from-file ~/.config/quark/hello.password
quark service create -f service-persistent.yaml --dry-run
quark service create -f service-persistent.yaml --wait
quark service url hello-public --public
```

At 1 CU/h for the two replicas it uses about 24 CU a day: `quark service stop hello-public` when
nobody needs it.

## Read next

- `quark explain service-spec`, `quark service expose --help`
