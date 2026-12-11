#!/usr/bin/env bash
# Optional end-to-end check for kubectl-nodes.
#
# This is intentionally gated: it talks to the current kubeconfig and expects a
# Kubernetes 1.36+ cluster. For DRA coverage, point the context at a cluster
# with a DRA driver installed.
set -euo pipefail

if [[ "${KUBECTL_NODES_E2E:-0}" != "1" ]]; then
  echo "skipping e2e; set KUBECTL_NODES_E2E=1 to run"
  exit 0
fi

command -v kubectl >/dev/null || {
  echo "kubectl is required" >&2
  exit 1
}
command -v jq >/dev/null || {
  echo "jq is required" >&2
  exit 1
}

BIN="${KUBECTL_NODES_BIN:-kubectl-nodes}"
command -v "$BIN" >/dev/null || {
  echo "kubectl-nodes binary not found: $BIN" >&2
  exit 1
}

kubectl get nodes >/dev/null
PLUGINS="$(kubectl plugin list 2>/dev/null || true)"
printf '%s\n' "$PLUGINS" | grep -q 'kubectl-nodes' || {
  echo "kubectl does not discover kubectl-nodes on PATH" >&2
  exit 1
}

echo "checking table output"
"$BIN" >/tmp/kubectl-nodes-table.txt
grep -q 'NODE' /tmp/kubectl-nodes-table.txt

echo "checking JSON output"
"$BIN" -o json >/tmp/kubectl-nodes.json
jq -e '.schemaVersion == "v1alpha1"' /tmp/kubectl-nodes.json >/dev/null
jq -e '.nodes | type == "array"' /tmp/kubectl-nodes.json >/dev/null

echo "checking YAML output"
"$BIN" -o yaml >/tmp/kubectl-nodes.yaml
grep -q 'schemaVersion:' /tmp/kubectl-nodes.yaml

echo "checking repeated runs are deterministic"
"$BIN" -o json >/tmp/kubectl-nodes-2.json
cmp /tmp/kubectl-nodes.json /tmp/kubectl-nodes-2.json

echo "e2e passed"
