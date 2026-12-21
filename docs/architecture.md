# Architecture

Quark is a compute and job manager on top of Kubernetes. One server process is the control plane:
it keeps users, limits, the queue and the ledger in SQLite, decides what runs where, creates the
pods itself, and fronts everything people touch: the API, the dashboard, the image registry, the
service gateway and the embedded Grafana.

```
            people, agents                         the internet
   dashboard · quark CLI · docker push           (optional, via tunnel)
                  │                                       │
                  ▼                                       ▼
┌──────────────────────────────────────┐          ┌─────────────┐
│ quark-server                         │◀─────────│ cloudflared │
│  :8080  API · dashboard · /v2 · /grafana        └─────────────┘
│  :8081  gateway (routes by Host)     │
│                                      │   scrape targets, queries
│  queue ─ admission ─ placement       │◀────────────────────────┐
│  job, service, node, usage controllers│                        │
│  SQLite + blobs on one volume        │                 ┌────────────┐   ┌─────────┐
└──────────────┬───────────────────────┘                 │ Prometheus │◀──│ Grafana │
               │ Kubernetes API                          └────────────┘   └─────────┘
               ▼
   namespaces quark-<user>: pods, services, secrets, volume claims
```

## Crates

| Crate | Role | Depends on |
|---|---|---|
| `quark-model` | Wire types and the rules that belong to data: parsing, validation, compute-unit arithmetic | |
| `quark-sched` | Queue order, admission, placement, backfill, estimates, ledger arithmetic. Pure functions over snapshots; no I/O and no clock of its own. | model |
| `quark-kube` | The `Cluster` trait: everything Quark asks of Kubernetes, and the only place pod specs are built. A real implementation and a fake for tests. | model |
| `quark-store` | SQLite persistence and the migrations | model |
| `quark-registry` | The OCI registry: router, blob storage, garbage collection, retention | model |
| `quark-gateway` | The reverse proxy for services and controls: routing by host, access, expiry pages | model |
| `quark-cloudflare` | The Cloudflare API client: tunnels, ingress rules, DNS records | |
| `quark-observe` | Prometheus and Grafana: scrape targets, pushed metrics, query confinement, dashboards from chart specs | model |
| `quark-server` | The binary: API, sign-in, controllers, and the glue between all of the above | all |
| `quark-cli` | The `quark` command | model |

The crates under the server each depend on a small trait for what they need from the rest (a route
lookup, a secret lookup, a list of targets) and ship an in-memory implementation for their tests.
The server implements those traits over the store. That keeps each crate testable alone.

## Decisions

**Quark places pods; Kubernetes runs them.** The scheduler in `quark-sched` picks a node for every
pod and the pod is pinned there. That is what lets Quark hold back a reserve on each node, promise
a queue order, and account for exactly what it admitted. Jobs are bare pods with
`restartPolicy: Never`; Quark owns attempts, retries and deadlines. Services are bare pods with
`restartPolicy: Always` behind a ClusterIP service; Quark owns scaling and rollouts. There are no
Kubernetes Jobs or Deployments for workloads.

**Quark builds every pod spec.** A spec in the API has an image, a command, resources and a few
named options. It has no way to say `hostPath`, `privileged`, `hostNetwork` or a runtime class.
`runtime: native` (running straight on the node, for hardware a container cannot reach) is a named
option gated by the `native_runtime` permission.

**Compute units come from admission, not from sampling.** A pod's rate is fixed when it is
admitted. The ledger records one interval per pod run, opened when the pod starts and closed when
it ends, with a heartbeat so an interval can be closed correctly after the server was away. Usage
in a window is the sum of `rate × overlap`. Limits are enforced by reservation: a job that starts
reserves `rate × max_runtime` in each window it can touch, and a service reserves its rate until
its `ttl` runs out or the window ends.

**The queue is strict by default.** Priority, then submission time. A job waits behind every job
ahead of it that could run on the same nodes, unless backfill can prove it will not delay them:
its `max_runtime` ends before the blocked job's earliest possible start, or it uses room the
blocked job cannot use. Preemption is off by default; when on, an `urgent` job may stop
`preemptible` jobs of lower priority, which go back to the queue.

**Nodes come and go.** A pod that vanishes with its node is an infrastructure failure, not the
job's: the job is queued again with reason `node_lost`, up to a platform cap, without spending one
of its `retries`. `QUARK_ATTEMPT` tells the workload it is running again so it can resume from a
checkpoint.

**One volume, one writer.** The server runs as a single replica with its database, image blobs and
archived logs on one persistent volume. Losing the pod loses nothing that was admitted: on start
it reads the cluster, reconciles pods against the database and closes ledger intervals from their
heartbeats.

**Secrets are write-only.** Values are encrypted at rest with a key the server gets from its
environment, materialised into the owner's namespace only while a workload uses them, and never
returned by the API.

**Nothing in the cluster needs to face the internet.** Private access goes through the gateway's
port on the nodes. Public access goes out through a Cloudflare tunnel that Quark creates and
steers through the Cloudflare API; the tunnel's connector is one pod that dials out.

**The server carries its own documentation.** The server embeds `web/dist` whole: the dashboard,
and at `/docs` the documentation site, which `npm run build` generates from the Markdown in
`docs/` (see [`web/docs-site`](../web/docs-site/README.md)). `/docs` is answered before the
dashboard's fallback and is never the app. Pages are `/docs/<slug>`; a trailing slash or
`index.html` redirects there with 308. A request that prefers `text/markdown` gets the page's
Markdown copy. `/docs/_assets/` is content-hashed and cached for good; any other path is the
docs' own 404. Pages are public and carry the dashboard's content security policy, since they
share its origin.

## Tenants and the edge

Every service and control gets its own hostname, `<name>-<owner>.<domain>`, on the gateway, and
Quark's dashboard and API keep the host of `QUARK_BASE_URL`, which no service or control may take.
Tenants share the gateway, and when an integration's domain covers the dashboard's host they share
a site with it too: `demo-ada.example.com` and `quark.example.com` are one site to a browser, so
`SameSite` does not separate them, and a page on one can set a cookie with `Domain=example.com`
that the browser then sends to the other. This is what a page served by one tenant's service can
and cannot do there.

- **It cannot read Quark's credentials.** The dashboard's session and CSRF cookies have no
  `Domain`, so the browser sends them only to Quark's own host. Whatever a browser does send, the
  gateway removes Quark's cookies (`quark_*`, `__Host-quark_*`, `__Secure-quark_*`) and the
  `Authorization` it consumed before forwarding, so a service never sees them.
- **It cannot set Quark's cookies through its answers.** The gateway drops every `Set-Cookie` of a
  service that names one of Quark's cookies, also when it is written without a name
  (`=quark_session=...`), which a browser sends back under the name its value begins with.
- **It cannot make the dashboard act for the visitor.** `SameSite=Lax` does let the browser attach
  the session to a form the page posts to Quark's host. Every unsafe API request must also carry
  `X-Quark-CSRF` with the value stored with the session, which only the dashboard's own script can
  read; a request without it is refused.
- **Its visitors' sign-ins open only its own host.** A gateway sign-in is a signed grant naming
  one hostname. Sent to another service, it is no sign-in at all.
- **It cannot plant a sign-in from script, over HTTPS.** A page can set a cookie for the parent
  domain with a longer `Path`, and the browser sends it to a sibling host ahead of the real one.
  Planted as `quark_session`, that would sign the visitor in to the dashboard as whoever owns
  the planted session; as `quark_gateway`, in to a neighbour's service as someone else. Over
  HTTPS the dashboard's cookies are `__Host-quark_session` and `__Host-quark_csrf` and the
  gateway's is `__Host-quark_gateway`, and only those names are read. A browser accepts a
  `__Host-` cookie only from the host itself, with no `Domain`, so a sibling cannot set one.
  Over plain HTTP there is no such prefix and the plain names are read: a domain shared by
  tenants who do not trust each other should be served over HTTPS.
- **It cannot frame Quark's pages.** The dashboard and the embedded Grafana let only Quark's own
  origin frame them, and the gateway's own pages (sign-in, controls) let nobody, so a page
  cannot lay them under buttons of its own. The dashboard's content security policy also loads
  script only from Quark's own origin.

Tests in `crates/quark-server/tests/exposure/same_site.rs`,
`crates/quark-gateway/tests/edge.rs` and `crates/quark-gateway/tests/access.rs` check the first
five claims; `the_page_comes_with_its_policy` in `crates/quark-server/src/web.rs` and
`crates/quark-gateway/tests/control.rs` check the last.

**Port mode** (`QUARK_GATEWAY_PORTS`) puts every service and control on the dashboard's own host,
one port each. Each port is its own origin, so a page on one cannot read another's responses or
the dashboard's, but browsers do not keep cookies apart by port: every port sees, and its script
can read and write, the cookies of the host.

- **Quark's cookies still never reach a service.** The gateway strips them on every port, as on
  hostnames.
- **A sign-in on one port opens no other.** The gateway's cookie on a port is named for that
  port (`quark_gateway_<port>`) and its grant names the route; one route's cookie sent to another
  port is no sign-in there. Single sign-on comes back to the port it started from.
- **Reading the CSRF cookie is not enough to act as the dashboard.** A page on another port can
  read `quark_csrf`, but sending it takes the `X-Quark-CSRF` header, which a browser sends to
  another origin only after a CORS preflight that the API never grants. The embedded Grafana's
  pages cannot send the header, and Quark adds it for them only when the request's `Origin` is
  the dashboard's own scheme, host and port, which a page on another port does not have.
- **Planting a session cookie is possible.** A page can set `quark_session` for the host itself,
  with no `Domain` needed, and `__Host-` names do not help over plain HTTP, which port mode
  usually is. It can sign the visitor in to the dashboard as someone else; it cannot take over
  the visitor's own session. Serve the dashboard over HTTPS on a host other than the one the
  ports are on, or keep port mode to people who trust each other.
- **A port is not handed straight to the next route.** Ports are given in turn through the
  range, so one that a removed service held is the last to be given again, and what a browser
  still keeps for it (a cached page, a service worker, the old route's cookie) has the whole
  range's turn to lapse. With every port of a small range in use, a freed port does go to the
  next route at once. The gateway never asks a browser for HTTP Basic credentials on a port,
  since a browser would go on sending them to whatever holds the port next.
- **Pages can make requests to each other's services with the visitor's cookies**, as any two
  sites can. A service that changes things on a request must check where the request came from,
  in either mode.

Tests in `crates/quark-server/tests/exposure/ports.rs` and `crates/quark-gateway/tests/ports.rs`
check the first two claims, and `another_origin_cannot_send_the_csrf_header` in `same_site.rs`
the third, with `an_origin_is_the_door_s_own_only_at_the_address_asked_for` in
`crates/quark-server/src/auth/session.rs` for Grafana's part of it.

**How the gateway decides where a request came from.** The host is the request's `Host` header
(or the authority of an absolute URI), never `X-Forwarded-Host`. On the private listener, the
scheme is `http`, since the gateway serves no TLS itself, and the client is the TCP peer:
forwarding headers there are ignored. On the public listener, forwarding headers are believed
only when the TCP peer falls in `QUARK_TRUSTED_PROXIES` or is the IP of one of Quark's own
connector pods that speaks for the hostname asked for. A platform integration's connector, in
Quark's namespace, speaks for every hostname. The connector of an account's own integration
runs in that account's namespace with a tunnel token the account chose, so it speaks only for
hostnames under its integration's domain and never for Quark's own: its owner cannot use it to
say who is visiting the dashboard or somebody else's service. Connector addresses are read from
the cluster; when it has not listed them for ten minutes, no connector is believed until it
does. From a peer that is believed:

- the scheme is the first value of `X-Forwarded-Proto`, and `https` when there is none;
- the client is `CF-Connecting-IP`, otherwise the last address of `X-Forwarded-For`, otherwise
  the peer;
- `X-Forwarded-For` passed on is the chain received (or `CF-Connecting-IP`) followed by the peer;
- `X-Forwarded-Proto: http` means the visitor came over plain HTTP: `GET` and `HEAD` get a 308 to
  `https`, anything else is refused.

From any other peer the scheme is `http`, the client is the peer and the headers are replaced. A
request for Quark's own host on the public listener is handed to the API inside the process, so
nothing outside can pretend to be the gateway. The client address the gateway decided is set as
the request's connection address, which the audit log and rate limits read, and the scheme it
decided travels with the request, where it chooses the names of the session's cookies.

## Requests

```
request ─▶ request id, access log ─▶ credential (cookie or bearer) ─▶ scope and role
        ─▶ handler ─▶ validate (model) ─▶ policy (model) ─▶ store / sched / cluster
        ─▶ audit entry for writes ─▶ change event for listeners
```

## Controllers

Each is a loop with one job, driven by cluster watches and a slow resync, safe to restart at any
point.

| Controller | Does |
|---|---|
| nodes | Mirrors cluster nodes into the store: readiness, capacity, what other tenants of the cluster have requested |
| scheduler | Takes a snapshot (nodes, running pods, queue, ledger), asks `quark-sched` what to start, and starts it |
| jobs | Follows job pods: starting, running, finished, lost. Enforces deadlines, retries, cancellation. Archives logs before deleting finished pods. |
| services | Keeps each service at its replica count, rolls changes, expires temporary ones, suspends on quota |
| ledger | Opens, heartbeats and closes usage intervals from pod lifecycles |
| routes | Keeps gateway hostnames, tunnel ingress rules and DNS records in line with what is exposed |
| registry | Runs retention and garbage collection on a schedule |
| dashboards | Keeps Grafana's dashboards in line with the store |
