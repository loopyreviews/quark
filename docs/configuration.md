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
| `QUARK_MASTER_KEY` | required | 32 random bytes in base64. Encrypts secrets and integration tokens at rest. Losing it loses them. |
| `QUARK_SETUP_TOKEN` | generated | Lets the first visitor create the admin. When generated, it is logged once at startup. |
| `QUARK_LOG_FORMAT` | `text` | `text` or `json` |

## Cluster

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_CLUSTER` | `in-cluster` | `in-cluster` (the pod's service account), `kubeconfig`, or `fake` (an in-memory cluster that pretends to run pods: for development and tests) |
| `QUARK_KUBECONFIG` | | With `kubeconfig`: the file. Required; the machine's default is never used. |
| `QUARK_KUBE_CONTEXT` | | With `kubeconfig`: the context. Required. |
| `QUARK_NAMESPACE` | `quark` | Quark's own namespace, where it runs and where it puts tunnel connectors |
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
| `QUARK_CLOUDFLARED_IMAGE` | a pinned `cloudflare/cloudflared` tag | The connector image |

## Metrics

| Variable | Default | Meaning |
|---|---|---|
| `QUARK_PROMETHEUS_URL` | off | Private Prometheus URL. Enables confined queries and dashboard definitions. The readiness probe controls `features.metrics`. Example `http://127.0.0.1:9090` when it runs beside the server |
| `QUARK_GRAFANA_URL` | off | Private Grafana HTTP origin without a path. Use with Prometheus. Grafana must reach `QUARK_API_INTERNAL_URL` for its provisioned data source. Example `http://127.0.0.1:3000` |
| `QUARK_METRICS_TOKEN` | generated | The bearer token Prometheus presents to `/metrics`, `/internal/prometheus/sd` and `/internal/metrics/pushed`. Give Prometheus the same value. |

The chart runs Prometheus and Grafana as containers in the server's pod, listening on localhost
only. Nothing but the server can reach them, which is what makes the embedded Grafana safe: it
trusts the user name the server passes it.
