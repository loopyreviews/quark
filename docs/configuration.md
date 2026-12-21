# Configuration

`quark-server` is configured by environment variables; each has a flag of the same name
(`QUARK_DATA_DIR` is `--data-dir`). The Helm chart in `deploy/chart` sets them from its values.
Any variable that holds a secret also accepts a `_FILE` variant naming a file to read it from.

## Server

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_DATA_DIR` | `/var/lib/quark` | The database, image blobs and archived logs. One volume, one writer. |
| `QUARK_LISTEN` | `0.0.0.0:8080` | The API, the dashboard, the registry (`/v2/`) and Grafana (`/grafana/`) |
| `QUARK_GATEWAY_LISTEN` | `0.0.0.0:8081` | The gateway for private access: answers every hostname it knows |
| `QUARK_PUBLIC_GATEWAY_LISTEN` | `0.0.0.0:8082` | The gateway the tunnel connector talks to: answers only hostnames that are published |
| `QUARK_BASE_URL` | `http://localhost:8080` | How people reach the dashboard and API. Used in links and redirects. |
| `QUARK_ALIAS_URLS` | none | Other addresses the dashboard and API answer at, separated by commas, each the root of a host like `QUARK_BASE_URL`. It is the same Quark under another name: people sign in at each address separately, since a browser keeps a session for one host. No service, control or user's domain may take an alias. The public gateway answers an alias whenever it answers the dashboard, so an alias outside the platform's domain works once its name is sent to the same tunnel. The registry, single sign-on for services and Grafana's own links stay at `QUARK_BASE_URL`. |
| `QUARK_LINK_URL` | `QUARK_BASE_URL` | Where the links Quark hands out lead: invites, the page that signs a command-line client in, the `url` of a job, a service or a dashboard. One of `QUARK_BASE_URL` and `QUARK_ALIAS_URLS`. |
| `QUARK_MASTER_KEY` | required | 32 random bytes in base64. Encrypts secrets and integration tokens at rest. Losing it loses them. |
| `QUARK_SETUP_TOKEN` | generated | Lets the first visitor create the admin. When generated, it is logged once at startup. |
| `QUARK_LOG_FORMAT` | `text` | `text` or `json` |

## Cluster

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_CLUSTER` | `in-cluster` | `in-cluster` (the pod's service account), `kubeconfig`, or `fake` (an in-memory cluster that pretends to run pods: for development and tests) |
| `QUARK_KUBECONFIG` | | With `kubeconfig`: the file. Required; the machine's default is never used. |
| `QUARK_KUBE_CONTEXT` | | With `kubeconfig`: the context. Required. |
| `QUARK_NAMESPACE` | `quark` | Quark's own namespace, where it runs and where it puts the tunnel connectors of platform integrations |
| `QUARK_API_INTERNAL_URL` | `http://quark.quark.svc.cluster.local:8080` | How workloads reach the API from inside the cluster: `QUARK_API_URL` and the metrics push address |
| `QUARK_STORAGE_CLASS` | cluster default | Storage class of volumes |
| `QUARK_NATIVE_RUNTIME_CLASS` | off | The runtime class behind `runtime: native`. Unset, native jobs are refused. |
| `QUARK_GPU_RESOURCE` | `nvidia.com/gpu` | The extended resource a spec's `gpu` count asks for |

User workloads run in one namespace per user, `quark-<username>`, which Quark creates.

## Registry

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_REGISTRY_PUSH_HOST` | host of `QUARK_BASE_URL` | What people `docker login` and push to. Cloudflare's free plan rejects request bodies over 100 MB with HTTP 413. Docker sends a layer in one request. For large layers use `quark image push ada/train:1 --docker train:latest` (16 MiB chunks by default) or push directly to the private registry address. A proxy rejection may never reach Quark. |
| `QUARK_REGISTRY_PULL_HOST` | `QUARK_REGISTRY_PUSH_HOST` | What the cluster's nodes pull from. On clusters whose nodes reach node ports on `localhost`, `localhost:<node port>` needs no TLS and no node configuration. |
| `QUARK_REGISTRY_INSECURE` | `false` | The push host is plain HTTP |

## Gateway

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_GATEWAY_PRIVATE_URL` | off | The private address of a service, with `{label}` standing for `<service>-<owner>`: `http://{label}.203-0-113-7.sslip.io:30081` or `https://{label}.apps.example.com` |
| `QUARK_GATEWAY_TUNNEL_TARGET` | `http://quark.quark.svc.cluster.local:8082` | Where tunnel connectors send traffic: the public gateway, as seen from inside the cluster |
| `QUARK_CLOUDFLARED_IMAGE` | `cloudflare/cloudflared:2026.12.2` | The connector image. Quark runs it as user 65532 with a read-only root filesystem and no capabilities, so another image must work that way too. |
| `QUARK_CLOUDFLARED_PROTOCOL` | `auto` | How connectors reach Cloudflare: `auto`, `http2` or `quic`. Choose `http2` where outbound UDP is blocked. |
| `QUARK_GATEWAY_PORTS` | off | Port mode, for installations without wildcard DNS: a range like `31000-31099`, at most 1000 ports, none of them one of Quark's own listeners. Each service and control also holds a port of it, kept for its life, and is reached at `http://<host of QUARK_BASE_URL>:<port>` whatever the `Host` header says. Ports are given in turn through the range, so a port that was given up is the last to be given again. The private gateway listens on every port of the range on `QUARK_GATEWAY_LISTEN`'s address; a port it cannot take stops start-up with an error naming this variable. Without `QUARK_GATEWAY_PRIVATE_URL`, the port address is a service's only private address. |
| `QUARK_TRUSTED_PROXIES` | none | Comma-separated addresses or CIDRs, like `10.0.0.0/8, 192.0.2.7`, whose `X-Forwarded-For`, `X-Forwarded-Proto` and `CF-Connecting-IP` the public gateway believes for every hostname, besides Quark's own connector pods. Set it when a proxy of your own, not a Quark connector, sends traffic to the public gateway. |

A port the gateway cannot bind stops the server at start-up with an error naming
`QUARK_GATEWAY_LISTEN` or `QUARK_PUBLIC_GATEWAY_LISTEN`.

Each tunnel connector is one pod, named after its integration and labelled
`quark.dev/kind=connector`, with the tunnel token in a Kubernetes secret beside it,
`quark-tunnel-<integration>`. The connector of a platform integration runs in Quark's namespace.
The connector of an account's own integration runs in that account's namespace,
`quark-<username>`, and is stopped while the account is disabled. A connector runs
`cloudflared tunnel --no-autoupdate --metrics 0.0.0.0:2000 run`, is ready when `/ready` on port
2000 answers, and sends traffic to `QUARK_GATEWAY_TUNNEL_TARGET`. Quark recreates it when it
disappears and replaces it when its token, image, protocol or target changes. Its CPU and memory
count against the node like any other pod, once.

The public gateway knows a connector by its pod's address, which it reads from the cluster as
the pods come and go. A platform integration's connector is believed about who the visitor is
for every hostname; the connector of an account's own integration only for hostnames under that
integration's domain, never for Quark's own. If the cluster has not listed the connectors for
ten minutes, none is believed until it does, and visitors then appear to come from the
connector's own address over plain HTTP.

Most service hostnames are published by the domain's wildcard DNS record. An explicit record is
made only for a name the wildcard does not cover, such as a domain's own apex or Quark's own host.
A resolver that looked such a name up before its record existed keeps the negative answer for up
to the zone's negative TTL, 30 minutes on Cloudflare, so a name asked for too early may take that
long to start working from some places.

## Metrics

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_PROMETHEUS_URL` | off | Private Prometheus URL. Enables confined queries and dashboard definitions. The readiness probe controls `features.metrics`. Example `http://127.0.0.1:9090` when it runs beside the server |
| `QUARK_GRAFANA_URL` | off | Private Grafana HTTP origin without a path. Use with Prometheus. Example `http://127.0.0.1:3000` |
| `QUARK_GRAFANA_DATASOURCE_URL` | `QUARK_API_INTERNAL_URL` | How Grafana reaches this API for the data source Quark gives it: an origin without a path. A Grafana in the server's own pod reaches it over loopback, like `http://127.0.0.1:8080`, because a pod's own Service address does not lead back to it on every cluster |
| `QUARK_METRICS_TOKEN` | generated | The bearer token Prometheus presents to `/metrics`, `/internal/prometheus/sd` and `/internal/metrics/pushed`. Give Prometheus the same value. |

The chart runs Prometheus and Grafana as containers in the server's pod, listening on localhost
only. Nothing but the server can reach them, which is what makes the embedded Grafana safe: it
trusts the user name the server passes it. Both reach the server over the pod's loopback too,
and the chart sets `QUARK_GRAFANA_DATASOURCE_URL` to say so.

## Email

Quark mails invite links, links to reset a forgotten password, and links that confirm a new
address. With none of these variables set, email is off until an admin turns it on in the
dashboard (Settings, Email) or with `quark settings email set`; set here, those settings are
read-only. Set `QUARK_MAIL_FROM` and exactly one way to send. A half-set group stops start-up
with an error naming the variable that is missing or wrong.

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_MAIL_FROM` | off | The address mail comes from, with an optional name: `Quark <noreply@example.com>` |
| `QUARK_MAIL_SES_REGION` | | Amazon SES, through its SMTP interface: the region of the verified identity, like `eu-west-1` |
| `QUARK_MAIL_SES_ACCESS_KEY_ID` | | The IAM user's access key ID |
| `QUARK_MAIL_SES_SECRET_ACCESS_KEY_FILE` | | A file holding the IAM user's secret access key. Quark derives the SMTP password from it. `QUARK_MAIL_SES_SECRET_ACCESS_KEY` takes the value itself. |
| `QUARK_MAIL_SES_PORT` | `465` | `465` (TLS) or `587` (STARTTLS) |
| `QUARK_MAIL_SMTP_URL_FILE` | | Any other mail server: a file holding a URL, `smtps://user:password@smtp.example.com:465` for TLS or `smtp://user:password@smtp.example.com:587?tls=required` for STARTTLS. Percent-encode special characters in the user and password. `QUARK_MAIL_SMTP_URL` takes the value itself. |
| `QUARK_MAIL_DIR` | | Development: write each email as an `.eml` file in this directory instead of sending it |
| `QUARK_MAIL_HELO` | host of `QUARK_BASE_URL` | The name the server gives itself to the mail server |

Links in email are built from `QUARK_BASE_URL`, so set it to the address people open. TLS is
checked against the operating system's certificate roots. Each step of a send has 10 seconds
and a whole send 30. An error gives the mail server's answer in one line and never the password.
