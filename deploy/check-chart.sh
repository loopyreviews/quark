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
validate_quark_chart --set ingress.enabled=true,ingress.host=quark.example.com,ingress.tlsSecret=quark-tls \
  --set prometheus.separateClaim=true,grafana.separateClaim=true,existingSecret=provided
reject_quark_values --set nodePort.enabled=true,nodePort.api=30081
reject_quark_values --set config.QUARK_CLUSTER=kubeconfig
reject_quark_values --set config.QUARK_LISTEN=0.0.0.0:3000
reject_quark_values --set config.QUARK_LOG_FORMAT=invalid
# Offline upgrades cannot look up the original key and must fail closed.
reject_quark_values --is-upgrade
