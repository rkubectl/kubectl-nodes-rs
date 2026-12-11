# Proposal

## Why

`kubectl describe node` shows capacity, allocatable, and aggregated pod requests, but there is no single read-only command that presents a per-resource ledger (total, allocated, free, faulty) across a cluster. The gap is larger for Dynamic Resource Allocation (DRA): devices are published in `ResourceSlice`, allocated through `ResourceClaim`, and their health is reported separately as device taints and device status conditions. Diagnosing "which GPUs are free on which node, and why is this card unusable?" currently means joining nodes, pods, ResourceSlices, and ResourceClaims by hand.

A focused Rust kubectl plugin can collect that state once, reconcile classic and DRA resources, and print a trustworthy inventory for both humans and automation.

## What Changes

- Add a new `kubectl-nodes` binary, invoked as `kubectl nodes`, that reads the cluster through the user's kubeconfig and never mutates it.
- Report, per node, a resource inventory ledger for:
  - classic resources: `cpu`, `memory`, `ephemeral-storage`, `pods`, hugepages, and extended resources (for example `nvidia.com/gpu`);
  - DRA resources: each published device/card, with its capacity keys, allocation state, and faults.
- For each resource or device, report **total**, **allocated**, **free**, and **faulty** where the source data supports it, with the fault reason/message when the API provides one.
- Compute classic allocation from scheduled, non-terminal pods using Kubernetes scheduler request semantics (init containers, sidecar containers, pod overhead, and pod-level requests).
- Compute DRA allocation by correlating `ResourceSlice` devices with allocated `ResourceClaim`s and the pods that consume them; use `consumedCapacity` for shareable devices.
- Report node status and faults from node conditions (`Ready`, pressure conditions, `NetworkUnavailable`) and DRA faults from device taints (`NoSchedule`/`NoExecute`), allocated-device `Ready` conditions, and binding-failure conditions.
- Keep node-local DRA capacity attributed to its node and present DRA pools that are accessible cluster-wide in a separate section, so per-node totals are not inflated.
- Default to a compact human-readable table. Support `-o json` and `-o yaml` with one normalized, stable schema for automation.
- Support all nodes by default, with optional node names and a node label selector; support `--context`, `--kubeconfig`, and `--no-dra`.
- Degrade gracefully when the DRA API is absent or not readable: print the classic inventory plus a warning; treat node and pod reads as required.
- Document installation, minimal read-only RBAC, output schemas, and fault semantics.

Initial compatibility target: Kubernetes 1.36+ for DRA (`resource.k8s.io/v1`), where device taints and binding conditions are beta and enabled by default. Kubernetes 1.34/1.35 clusters remain best-effort: classic inventory works, but DRA fault data may be missing or gated. Supporting DRA betas is out of scope for this change.

## Capabilities

### New Capabilities

- `node-inventory`: collect, reconcile, and render cluster node resource inventory across classic and DRA resources in human-readable and machine-readable forms.

### Modified Capabilities

None.

## Impact

- New Rust implementation in `src/` plus integration tests and fixtures; `Cargo.toml` gains async Kubernetes client, CLI, serialization, `k8s-quantity`, and table-rendering dependencies.
- Raises the crate MSRV to 1.98 (required by `k8s-quantity` 0.8.2); `k8s-quantity` supplies the quantity parsing, ordering, and checked arithmetic used by the ledger.
- New plugin packaging/distribution behavior: the binary must be named `kubectl-nodes` and be on `PATH` for kubectl discovery.
- Requires read-only access to nodes, pods (all namespaces), `resourceslices.resource.k8s.io`, and `resourceclaims.resource.k8s.io`; no write verbs and no cluster-side deployment.
- Adds a documented JSON/YAML inventory contract and a human table contract that downstream scripts may depend on.
- Verification needs unit tests for request aggregation, quantity math, DRA correlation, and fault extraction, plus fixture-based output tests; an optional kind-based DRA check is documented but not required to run by default.
