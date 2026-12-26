# Deploy Quark

Use one release per namespace and one control plane per managed cluster. Quark creates
`quark-<username>` namespaces. The chart installs a single-replica Deployment with a
`Recreate` strategy. Allow downtime for updates. Never start a second writer on the
database, even if the volume supports multiple mounts.

## Install and sign in

Use a dedicated kubeconfig for the intended cluster. The examples run from the repository
root. Set `K` to that file's absolute path, and `REV` to a published commit SHA. You need
permission to install a ClusterRole and binding, a default storage class or an explicit
one, and nodes that can pull the images. Review the [role](../deploy/chart/templates/rbac.yaml)
before installing. Pod creation, Secret writes and node proxy access are powerful
cluster-wide privileges. Restrict access to Quark's namespace, Helm history and images.

```sh
: "${K:?Set K to the kubeconfig path}" "${REV:?Set REV to a published image tag}"
helm --kubeconfig "$K" install quark deploy/chart -n quark --create-namespace \
  --set-string image.tag="$REV" --wait --timeout 10m
kubectl --kubeconfig "$K" -n quark get pods,pvc,services
kubectl --kubeconfig "$K" -n quark get secret quark-setup \
  -o go-template='{{index .data "setup-token" | base64decode}}{{"\n"}}'
kubectl --kubeconfig "$K" -n quark port-forward service/quark 8080:8080
```

Open <http://localhost:8080>, use the setup token privately to create the first admin,
then stop the port forward. Check `/healthz` for process health and `/readyz` for database
and cluster readiness. If the pod stays Pending, inspect its events and the PVC's
storage class and node affinity. For startup failures check each container separately
with `kubectl --kubeconfig "$K" -n quark logs deployment/quark -c server` (or
`prometheus`, `grafana`).

### Credentials

Helm generates the Opaque Secret `quark-setup` once and looks it up on subsequent
installs and upgrades. The chart refuses to generate credentials during an upgrade or
while `quark-data` exists. **Keep an encrypted backup of the Secret off the node.**
A different master key cannot decrypt stored credentials. Protect Helm's release Secrets
and any rendered output too. Offline template rendering cannot look up the live key.
Use Helm against the cluster for upgrades. For manifest-based deployment provide
`existingSecret` from the outset.

To manage credentials externally, set `existingSecret` to a Secret in the release namespace.
Its three keys, expressed as Kubernetes `stringData`, are as follows.

| Key | Value | Server variable |
|---|---|---|
| `master-key` | 32 cryptographically random bytes encoded as base64 text | `QUARK_MASTER_KEY` |
| `setup-token` | Random first-admin token | `QUARK_SETUP_TOKEN` |
| `metrics-token` | Independent random bearer token | `QUARK_METRICS_TOKEN` |

Use single-line values without trailing newlines. Kubernetes `data` adds another base64
layer. The server reads the three values through Secret references. Prometheus sees
only the metrics key as a file. Keep the Secret name and master key stable. After changing
a token in an external Secret, restart the Deployment to refresh environment variables.

## Configuration

Start with [values.yaml](../deploy/chart/values.yaml). Put overrides in a private
file, set `VALUES` to its path, and pass the same `-f "$VALUES"` argument to install and every upgrade.

| Values | Effect |
|---|---|
| `image.repository`, `image.tag`, `image.pullPolicy`, `imagePullSecrets` | Default `ghcr.io/breezyindustries/quark:latest`. Use a SHA for reproducible upgrades. Pull policy defaults to `Always` for all containers. Pull secrets are a list of objects with a `name`. |
| `nodeSelector` | Map of node labels. Set before first bind for node-local storage. |
| `persistence.size`, `persistence.storageClass` | One 20Gi ReadWriteOnce claim by default. An empty class selects the cluster default. |
| `prometheus.enabled`, `grafana.enabled` | Both default to true. Switch either off independently or use [minimal.yaml](../deploy/examples/minimal.yaml). |
| Each sidecar's `image`, `separateClaim`, `size`, `storageClass` | Override the full image reference. With `separateClaim: true`, allocate `quark-prometheus` (5Gi) or `quark-grafana` (1Gi). Changing layout requires an offline data copy. |
| `prometheus.retentionTime`, `prometheus.retentionSize` | Default 7d and 2GB. Leave extra room for the write-ahead log and active chunks. Monitor free space for registry blobs and logs. |
| `resources`, `prometheus.resources`, `grafana.resources` | CPU and memory requests and limits. Defaults request 250m CPU and 512Mi in total. |
| `terminationGracePeriodSeconds` | 60 seconds by default. Allow enough time for shutdown and flushing storage. |
| `retain`, `maintenance` | Retain generated Secret and claims by default. Maintenance sets replicas to zero for an offline restore. |
| `existingSecret`, `kubeconfigSecret` | External credentials as above, and optionally a Secret mounted at `/etc/quark/kube`. |
| `nodePort.enabled`, `nodePort.api`, `nodePort.gateway` | Off by default. Expose the API and registry on 30080 and the private gateway on 30081. Choose distinct free ports in the cluster's NodePort range. |
| `ingress.enabled`, `ingress.className`, `ingress.host`, `ingress.tlsSecret`, `ingress.annotations` | Off by default. Provide a host when enabled. Routes all paths to port 8080. Configure TLS, large registry uploads, streaming and timeouts at the ingress controller. The event stream and followed logs are marked `X-Accel-Buffering: no`, so nginx passes them on as they are written without an annotation. |
| `mail.provider`, `mail.from`, `mail.ses.*`, `mail.secretName`, `mail.secretKey`, `mail.helo` | Off by default, which leaves email to the dashboard. See [Email](#email). |

All non-secret [server settings](configuration.md) use their exact names under `config`.
Empty strings omit overrides. The chart derives `QUARK_NAMESPACE` and internal Service
URLs from the release namespace. The `quark` ClusterIP exposes API/registry on 8080,
private gateway on 8081 and the tunnel target on 8082. Listener overrides change the
container ports and probes. Bind to all pod interfaces so probes and loopback scrapes work.
Set `QUARK_BASE_URL` to the actual browser origin and adjust the internal URLs for a
custom DNS suffix. When people reach the dashboard under more than one name, list the
others in `QUARK_ALIAS_URLS` and choose with `QUARK_LINK_URL` which one links lead to.
`QUARK_STORAGE_CLASS` controls workload volumes separately.

The default `in-cluster` mode projects a rotating service-account token. For `kubeconfig`
mode set `kubeconfigSecret`, `QUARK_KUBECONFIG` (for example `/etc/quark/kube/config`)
and `QUARK_KUBE_CONTEXT`. Use `fake` only for development. Prometheus discovers nodes
in the hosting cluster. The chart sets loopback URLs for enabled sidecars, in both
directions: the sidecars reach the server over the pod's loopback as well. Override
`QUARK_PROMETHEUS_URL` or `QUARK_GRAFANA_URL` when providing your own service. A
Grafana of your own queries the server at `QUARK_API_INTERNAL_URL`, or at
`QUARK_GRAFANA_DATASOURCE_URL` when that is set. Keep Grafana isolated because it
trusts Quark's identity header. Never publish ports 3000 or 9090. Grafana's browser
path is `/grafana/`.

### Email

Email can be set up by an admin in the dashboard, sealed under the master key, or by the chart,
which makes the dashboard's settings read-only. For the chart, keep the secret in a Secret of
your own in the release namespace: the chart mounts that one key as a file and points
`QUARK_MAIL_SES_SECRET_ACCESS_KEY_FILE` or `QUARK_MAIL_SMTP_URL_FILE` at it, so the value is
never in the environment or in Helm's release. For Amazon SES:

```sh
kubectl --kubeconfig "$K" -n quark create secret generic quark-mail \
  --from-file=ses-secret=./ses-secret-access-key
```

```yaml
mail:
  provider: ses
  from: Quark <noreply@example.com>
  ses: {region: eu-west-1, accessKeyId: AKIAIOSFODNN7EXAMPLE, port: 465}
  secretName: quark-mail
  secretKey: ses-secret
```

For another mail server set `provider: smtp` and put a URL like
`smtps://user:password@smtp.example.com:465` under the key. The chart refuses a half-set `mail`
block. The pod reads the file at start, so restart the Deployment after changing the Secret.
Setting up SES itself is in [administration](guide/administration.md#email).

## No ingress or existing registry

Use [node-port.yaml](../deploy/examples/node-port.yaml) as a starting point. Replace
`ada`, `local-path` and the example DNS names. Point `quark.example.com` and
`*.apps.example.com` at reachable nodes on the private network. Restrict NodePorts to
trusted clients. The example assumes a protected network with plain HTTP. Prefer a TLS
proxy for real credentials. Docker clients need the HTTP push host explicitly allowed
as an insecure registry when using this example.

1. Bootstrap from the public release images. A cluster with no outbound access needs
   all enabled images staged first. On a connected machine pull the matching Linux
   architecture of Quark, Prometheus and Grafana and transfer them with `docker save`.
   Import the archive into each eligible node's Kubernetes image store, or use a
   temporary registry reachable from the nodes. Use the exact image names and tags
   and set `image.pullPolicy: IfNotPresent`. Some VM runtimes have a separate cache
   and require a reachable registry even if the host has the images.
2. Install with `-f deploy/examples/node-port.yaml` after adapting a private copy.
   Select the storage node before scheduling. Check that the provisioner supports
   non-root writes by UID/GID 65532 or prepare the backing directories accordingly.
   Local-path storage pins data to that node. Moving the selector alone cannot move data.
3. Use a registry-scoped Quark token for Docker login at `quark.example.com:30080`.
   Push images such as `quark.example.com:30080/ada/train:1`. The API and registry
   share the same port. On nodes where NodePorts answer on loopback, Quark can
   give the runtime `localhost:30080` as its pull host. Verify this from each node.
   Otherwise use a node-reachable registry hostname and configure runtime TLS trust.
   Workloads still reach the API by Service DNS. The private gateway routes by Host,
   for example `http://train-ada.apps.example.com:30081`. No inbound public route is needed.

### No wildcard DNS

Where the nodes are reached by one machine name and nothing resolves `*.apps.example.com`, give
each service a port instead. Set `nodePort.gatewayPorts` to a range within 30000-32767, at most
300 wide, that `nodePort.api` and `nodePort.gateway` are not in:

```yaml
nodePort:
  enabled: true
  api: 30080
  gateway: 30081
  gatewayPorts: "31000-31099"
config:
  QUARK_BASE_URL: http://quark.example.com:30080
```

The chart exposes every port of the range on the `quark-node` service and sets
`QUARK_GATEWAY_PORTS` to it. Each service and control then gets a port of its own and is reached
at `http://quark.example.com:31000`, `http://quark.example.com:31001` and so on, on the host of
`QUARK_BASE_URL`. A service keeps its port for its whole life and the port is given to the next
one when it is deleted. When every port is taken, new services are still made, and their
`message` says they have no address yet. Allow the range through any firewall between people and
the nodes, and read what tenants can do to each other in this mode in
[architecture](architecture.md#tenants-and-the-edge) before choosing it for people who do not
trust each other.

## Upgrade and remove

Back up first. Preserve the release name, namespace, claim layout, storage class and
credential source. Use the new chart with the corresponding published SHA.

```sh
helm --kubeconfig "$K" upgrade quark deploy/chart -n quark -f "$VALUES" \
  --set-string image.tag="$REV" --wait --timeout 10m
kubectl --kubeconfig "$K" -n quark rollout status deployment/quark
```

Check readiness, sign-in and an image pull. A database migration can prevent an older
binary from opening the data. Restore the pre-upgrade backup with its matching image
if needed. `helm --kubeconfig "$K" uninstall quark -n quark --wait` retains the generated
Secret and claims by default. Reinstall with the same name and namespace to reuse them.
Deleting the namespace also deletes the retained objects. For a deliberate purge set
`retain: false` in an upgrade **before** uninstall. External Secrets stay unmanaged.
Check the storage class reclaim policy before deleting any claim.

## Offline backup and restore

The default claim has `server/` (SQLite including any WAL, registry blobs and archived
logs), `prometheus/` (TSDB) and `grafana/` (Grafana database and plugins). User workload
volumes live in other namespaces and need separate backups. Back up every dedicated
sidecar claim as well. Keep a copy of the image tags, chart version and private values.
Store backups on encrypted storage outside the cluster with restricted access.

Set `BACKUP` to an empty, protected directory outside the checkout. Stop writes before copying. For a node-pinned volume use the same node selector on the
[temporary copy pod](../deploy/maintenance.yaml), especially when restoring an unbound
claim. For a dedicated claim change the copy pod's `claimName` and archive its matching
directory separately. Omit directories of disabled sidecars that have never run.

```sh
set -eu
umask 077
: "${BACKUP:?Set BACKUP to the secure backup directory}"
kubectl --kubeconfig "$K" -n quark scale deployment/quark --replicas=0
kubectl --kubeconfig "$K" -n quark wait --for=delete pod -l app.kubernetes.io/name=quark --timeout=3m
kubectl --kubeconfig "$K" -n quark get secret quark-setup -o jsonpath='{.data}' > "$BACKUP/credentials.json"
kubectl --kubeconfig "$K" -n quark apply -f deploy/maintenance.yaml
kubectl --kubeconfig "$K" -n quark wait --for=condition=Ready pod/quark-copy --timeout=3m
kubectl --kubeconfig "$K" -n quark exec quark-copy -- tar -C /data -cf - server prometheus grafana > "$BACKUP/data.tar"
tar -tf "$BACKUP/data.tar" > "$BACKUP/inventory.txt"
kubectl --kubeconfig "$K" -n quark delete pod quark-copy --wait
kubectl --kubeconfig "$K" -n quark scale deployment/quark --replicas=1
```

For external credentials substitute the original Secret name. Verify the archive inventory
and periodically rehearse a restore.

For disaster recovery use an empty namespace, empty claims, the backed-up image and
the same layout. Make sure the previous writer is stopped. The following procedure
requires `jq` and uses an externally managed restored Secret. Keep `existingSecret` in
your values for future upgrades. Repeat the copy steps for all claims before resuming.

```sh
set -eu
kubectl --kubeconfig "$K" create namespace quark
jq '{apiVersion:"v1",kind:"Secret",metadata:{name:"quark-restored"},type:"Opaque",data:.}' "$BACKUP/credentials.json" |
  kubectl --kubeconfig "$K" -n quark create -f -
helm --kubeconfig "$K" install quark deploy/chart -n quark -f "$VALUES" \
  --set-string image.tag="$REV" --set existingSecret=quark-restored,maintenance=true
kubectl --kubeconfig "$K" -n quark apply -f deploy/maintenance.yaml
kubectl --kubeconfig "$K" -n quark wait --for=condition=Ready pod/quark-copy --timeout=3m
kubectl --kubeconfig "$K" -n quark exec -i quark-copy -- tar -C /data -xf - < "$BACKUP/data.tar"
kubectl --kubeconfig "$K" -n quark delete pod quark-copy --wait
helm --kubeconfig "$K" upgrade quark deploy/chart -n quark -f "$VALUES" \
  --set-string image.tag="$REV" --set existingSecret=quark-restored,maintenance=false --wait --timeout 10m
```

Verify sign-in, decryption through a workload that uses an existing secret, a registry
pull, an archived log and dashboards before reopening access.
