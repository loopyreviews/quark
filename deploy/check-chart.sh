#!/usr/bin/env bash
# Run from the repository root with Helm and kubeconform on PATH.
set -euo pipefail
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
touch "$temp/kubeconfig"
function render_quark_chart() {
  helm --kubeconfig "$temp/kubeconfig" template quark deploy/chart "$@"
}
function validate_quark_chart() {
  helm --kubeconfig "$temp/kubeconfig" lint --strict deploy/chart "$@"
  render_quark_chart "$@" | kubeconform -strict -summary -kubernetes-version 1.32.0
}
function reject_quark_values() {
  if render_quark_chart "$@" > /dev/null 2>&1; then
    echo "The chart unexpectedly accepted $*." >&2
    exit 1
  fi
}
kubeconform -strict -summary -kubernetes-version 1.32.0 deploy/maintenance.yaml
validate_quark_chart
validate_quark_chart -f deploy/examples/minimal.yaml
validate_quark_chart -f deploy/examples/node-port.yaml
validate_quark_chart -f deploy/examples/node-port.yaml --set nodePort.gatewayPorts=31000-31099
validate_quark_chart --set ingress.enabled=true,ingress.host=quark.example.com,ingress.tlsSecret=quark-tls \
  --set prometheus.separateClaim=true,grafana.separateClaim=true,existingSecret=provided
reject_quark_values --set nodePort.enabled=true,nodePort.api=30081
reject_quark_values --set config.QUARK_CLUSTER=kubeconfig
reject_quark_values --set config.QUARK_LISTEN=0.0.0.0:3000
reject_quark_values --set config.QUARK_LOG_FORMAT=invalid
reject_quark_values --set config.QUARK_CLOUDFLARED_PROTOCOL=udp
reject_quark_values --set nodePort.gatewayPorts=31000-31099
reject_quark_values -f deploy/examples/node-port.yaml --set nodePort.gatewayPorts=29000-29010
reject_quark_values -f deploy/examples/node-port.yaml --set nodePort.gatewayPorts=31000-31300
reject_quark_values -f deploy/examples/node-port.yaml --set nodePort.gatewayPorts=30070-30090
reject_quark_values -f deploy/examples/node-port.yaml --set nodePort.gatewayPorts=31099-31000
reject_quark_values -f deploy/examples/node-port.yaml --set nodePort.gatewayPorts=31000
# Port mode reaches the pod through every port of the range, and tells the server the range.
ports=$(render_quark_chart -f deploy/examples/node-port.yaml --set nodePort.gatewayPorts=31000-31099)
if [ "$(grep -c 'nodePort: 31' <<<"$ports")" != 100 ] \
  || ! grep -A1 'name: QUARK_GATEWAY_PORTS' <<<"$ports" | grep -q '"31000-31099"'; then
  echo "Port mode must expose every port of the range and set QUARK_GATEWAY_PORTS." >&2
  exit 1
fi
# The Grafana sidecar is told to reach the server over the pod's loopback, on the port the server
# listens on: a pod's own Service address does not lead back to it on every cluster. A Grafana
# elsewhere is left to reach the server as workloads do.
function grafana_source() {
  render_quark_chart "$@" | grep -A1 'name: QUARK_GRAFANA_DATASOURCE_URL' | tail -n 1 || true
}
if ! grafana_source | grep -q '"http://127.0.0.1:8080"' \
  || ! grafana_source --set config.QUARK_LISTEN=0.0.0.0:9000 | grep -q '"http://127.0.0.1:9000"' \
  || [ -n "$(grafana_source --set grafana.enabled=false)" ] \
  || [ -n "$(grafana_source --set config.QUARK_GRAFANA_URL=http://grafana.example.com:3000)" ]; then
  echo "The Grafana sidecar, and only the sidecar, must reach the server over loopback." >&2
  exit 1
fi
# Email: the secret is mounted as a file and only its path is in the environment. A half-set
# mail block is refused, as the server refuses a half-set environment.
ses="mail.provider=ses,mail.from=noreply@example.com,mail.ses.region=eu-west-1"
ses="$ses,mail.ses.accessKeyId=AKIAIOSFODNN7EXAMPLE,mail.secretName=quark-mail,mail.secretKey=ses-secret"
smtp="mail.provider=smtp,mail.from=noreply@example.com,mail.secretName=quark-mail,mail.secretKey=smtp-url"
validate_quark_chart --set "$ses"
validate_quark_chart --set "$smtp,mail.helo=quark.example.com"
reject_quark_values --set mail.provider=ses,mail.from=noreply@example.com
reject_quark_values --set mail.provider=smtp,mail.secretName=quark-mail,mail.secretKey=smtp-url
reject_quark_values --set mail.from=noreply@example.com
reject_quark_values --set "${ses/mail.ses.region=eu-west-1/mail.ses.region=}"
reject_quark_values --set "$ses,mail.ses.port=25"
mail=$(render_quark_chart --set "$ses" --show-only templates/deployment.yaml)
if ! grep -A1 'name: QUARK_MAIL_SES_SECRET_ACCESS_KEY_FILE' <<<"$mail" | grep -q /etc/quark/mail/secret \
  || ! grep -q 'mountPath: /etc/quark/mail' <<<"$mail" \
  || ! grep -q 'key: "ses-secret", path: secret' <<<"$mail" \
  || grep -q 'QUARK_MAIL' <<<"$(render_quark_chart --show-only templates/deployment.yaml)"; then
  echo "Email must come from a mounted Secret, and be off unless mail.provider is set." >&2
  exit 1
fi
# Offline upgrades cannot look up the original key and must fail closed.
reject_quark_values --is-upgrade
# Quark writes services and secrets with server-side apply. Without the create verb the first
# job or service on a real cluster is refused, and nothing short of a real cluster shows it.
if ! render_quark_chart --show-only templates/rbac.yaml \
  | grep -A1 'resources: \[services, secrets\]' | grep -q 'verbs: \[create, patch, delete\]'; then
  echo "The cluster role must let Quark create, patch and delete services and secrets." >&2
  exit 1
fi
