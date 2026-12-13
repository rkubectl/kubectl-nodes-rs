# kubectl-nodes

A read-only kubectl plugin that shows per-node resource inventory for classic
Kubernetes resources and Dynamic Resource Allocation (DRA) devices.

`kubectl describe node` shows capacity, allocatable, and aggregate pod
requests. It does not give you one ledger across the cluster, and it does not
join DRA `ResourceSlice` devices with `ResourceClaim` allocations and device
health. `kubectl nodes` does that in one command.

## Requirements

- Rust 1.98 or newer to build.
- Kubernetes 1.36 or newer for the supported DRA surface. DRA device taints
  and binding conditions are beta/default there.
- Kubernetes 1.34/1.35 are best-effort: classic inventory works, but DRA fault
  data may be missing or gated.
- Read-only RBAC: `list` on nodes, pods, `resourceslices.resource.k8s.io`, and
  `resourceclaims.resource.k8s.io`.

## Install

From crates.io:

```console
cargo install kubectl-nodes
kubectl plugin list | grep kubectl-nodes
```

From a checkout:

```console
cargo install --path kubectl-nodes
kubectl plugin list | grep kubectl-nodes
```

The executable is named `kubectl-nodes`, so kubectl discovers it as
`kubectl nodes`. The library crate is `kubectl-nodes-lib`; the binary crate is
`kubectl-nodes`. A release binary can also be copied onto `PATH`.

Apply the example RBAC in [examples/rbac.yaml](examples/rbac.yaml), then bind it
to your user or service account:

```console
kubectl apply -f examples/rbac.yaml
kubectl create clusterrolebinding kubectl-nodes-reader \
  --clusterrole=kubectl-nodes-reader --user="$(kubectl config view --minify -o jsonpath='{.contexts[0].context.user}')"
```

The plugin never writes to the cluster.

## Usage

```console
kubectl nodes
kubectl nodes node-a node-b
kubectl nodes -l node-role.kubernetes.io/worker=
kubectl nodes -o json
kubectl nodes -o yaml
kubectl nodes --group-by driver,type
kubectl nodes --group-by pool
kubectl nodes --group-by name
kubectl nodes --include-extended
kubectl nodes --no-dra
kubectl nodes --context my-context
kubectl nodes --kubeconfig ~/.kube/config
```

| Flag | Meaning |
| --- | --- |
| `-o, --output <table\|json\|yaml>` | Output format. Defaults to `table`. |
| `-l, --selector <SELECTOR>` | Node label selector. |
| `--context <CONTEXT>` | Kubeconfig context. |
| `--kubeconfig <PATH>` | Kubeconfig file. |
| `--group-by <KEYS>` | DRA grouping keys: `driver`, `type`, `pool`, or `name`. Defaults to `driver,type`. |
| `--include-extended` | Include classic extended resources in the table when DRA data is present. |
| `--no-dra` | Skip ResourceSlice and ResourceClaim reads. |

Positional node names and `--selector` combine. A named node that does not
exist is an error. `--no-dra` makes no DRA API calls and emits no DRA warning.
`--group-by name` switches back to one row per DRA device.

## Human output

Each node has its own table section. Classic resources are listed per resource,
and DRA devices are summarized by default:

```text
NODE node-a  Ready
 RESOURCE   CLASS  TOTAL  ALLOCATABLE  UNAVAILABLE  ALLOCATED  FREE  FAULTY  REASON
 cpu        core   8      7500m        500m         2500m      5     -       -
 memory     core   32Gi   30Gi         2Gi          6Gi        24Gi  -       -

NODE node-b  NotReady
 RESOURCE   CLASS  TOTAL  ALLOCATABLE  UNAVAILABLE  ALLOCATED  FREE  FAULTY  REASON
 cpu        core   4      4             -            0           4     -       -

DRA SUMMARY (grouped by driver,type)
SCOPE         DRIVER           TYPE  DEVICES  ALLOCATED  FREE  FAULTY  CAPACITY
node-local    gpu.example.com  gpu   8        6          2     1       memory=640Gi
cluster-wide  net.example.com  nic   4        2          2     0       bandwidth=400G
```

`type` comes from the driver-published `attributes["type"]` string and falls
back to `unknown`. Node-local and cluster-wide groups are kept separate.
`ALLOCATED`, `FREE`, and `FAULTY` are device counts; they can overlap for
shareable or faulty devices. `CAPACITY` is the sum per capacity key. `pool` is
another useful grouping key when pools are not one-per-node; because pool names
are scoped to a driver, `--group-by pool` implicitly includes `driver`.

When DRA data is present, classic extended resources are hidden from the table
by default because they overlap with the DRA inventory. Use
`--include-extended` to show them as well. Without DRA, extended resources are
shown normally.

Use `--group-by name` for the detailed per-device view, including the cluster-wide
DRA table:

```text
NODE node-a  Ready
 RESOURCE                         CLASS  TOTAL         ALLOCATED     FREE          FAULTY  REASON
 gpu.example.com/pool-a/gpu-0     dra    memory=80Gi   memory=80Gi   memory=0      -       -
 gpu.example.com/pool-a/gpu-2     dra    memory=80Gi   memory=0      memory=0      Yes     taint gpu.example.com/health
```

Node-level fault reason labels appear on a `FAULTS` line under each node section.
Pending claims appear in their own section:

```text
PENDING DRA CLAIMS
SCOPE    NAMESPACE  CLAIM    NODE    RESERVED FOR
node     ml         pending  node-a  ml/pending
```

Empty cells are `-`. Ordering is deterministic: nodes by name, classic
resources in `cpu`, `memory`, `ephemeral-storage`, `pods`, hugepage, then
lexicographic order; groups by scope and grouping keys; devices by driver,
pool, and name in `--group-by name` mode.

Memory, hugepages, and ephemeral storage are shown in the largest readable
binary unit. Exact wire values remain available in JSON/YAML output.

## Machine output

`-o json` and `-o yaml` emit one `schemaVersion: v1alpha1` document on
stdout. Quantities are Kubernetes quantity strings. The shape is stable:

```json
{
  "schemaVersion": "v1alpha1",
  "nodes": [
    {
      "name": "node-a",
      "uid": "...",
      "status": "Ready",
      "schedulable": true,
      "conditions": [],
      "faults": [],
      "resources": [
        {
          "name": "cpu",
          "class": "core",
          "capacity": "8",
          "allocatable": "7500m",
          "unavailable": "500m",
          "allocated": "2500m",
          "free": "5",
          "overcommitted": false,
          "faulty": false,
          "faults": []
        }
      ],
      "draDevices": [
        {
          "driver": "gpu.example.com",
          "pool": "pool-a",
          "name": "gpu-0",
          "capacity": {"memory": "80Gi"},
          "allocated": {"memory": "80Gi"},
          "free": {"memory": "0"},
          "faultyCapacity": {"memory": "0"},
          "shareable": false,
          "attributes": {"productName": "H100"},
          "allocations": [
            {
              "claim": {"namespace": "ml", "name": "train", "uid": "..."},
              "request": "gpu",
              "shareId": null,
              "consumed": {"memory": "80Gi"},
              "pods": [{"namespace": "ml", "name": "train-0", "uid": "...", "node": "node-a"}]
            }
          ],
          "faults": []
        }
      ]
    }
  ],
  "clusterWide": {"draDevices": [], "pendingClaims": []},
  "draGroups": [
    {
      "scope": "node",
      "group": {"driver": "gpu.example.com", "type": "gpu"},
      "devices": 8,
      "allocated": 6,
      "free": 2,
      "faulty": 0,
      "capacity": {"memory": "640Gi"}
    }
  ],
  "warnings": []
}
```

- `capacity` is the node's capacity for classic resources; for DRA devices it
  is the published device capacity.
- `allocatable` is what the scheduler may use. `unavailable` is
  `capacity - allocatable`, floored at zero.
- `allocated` is scheduler-visible requests for classic resources or allocated
  capacity for DRA devices.
- `free` is `allocatable - allocated` for classic resources, and remaining
  usable device capacity for DRA. It never goes negative.
- `faulty` and `faults` carry the source signal and reason.
- `clusterWide` always exists, even when empty, so consumers get a stable shape.
- `draGroups` contains the selected grouped view. `draDevices` always remains
  available in detail; in `--group-by name` mode `draGroups` is empty.
- `warnings` contains non-fatal collection/analysis issues such as an incomplete
  DRA pool.

## What is counted

Classic allocation uses Kubernetes scheduler request aggregation for every
non-terminal pod bound to the node:

- regular containers and sidecars (`restartPolicy: Always`) are summed;
- each non-restartable init container counts at its peak together with the
  sidecars started before it;
- pod-level requests replace container-derived values for `cpu`, `memory`, and
  hugepages;
- pod `spec.overhead` is added once.

DRA inventory groups `ResourceSlice` objects by driver and pool, takes only the
highest generation, and excludes incomplete pools with a warning. Devices are
attributed to a node when the slice or device names one. `allNodes` and
`nodeSelector` pools are reported in the cluster-wide section and never inflate
per-node totals.

The summary groups node-local and cluster-wide devices separately. The default
key is `driver,type`; `type` is read from `attributes["type"]` with an `unknown`
fallback. `--group-by pool` and combinations such as `driver,pool,type` are
supported. `--group-by name` means no aggregation: one row per device.

Allocations come from `ResourceClaim.status.allocation.devices.results`.
Exclusive devices consume their full capacity; shareable devices use
`consumedCapacity`. Claims without an allocation are reported as pending, not
allocated. Direct claims, template-generated claims, and `reservedFor` pod UIDs
are all correlated.

## Faults

- Node `Ready=False`/`Unknown`, `MemoryPressure`, `DiskPressure`,
  `PIDPressure`, and `NetworkUnavailable` produce node faults.
- An extended resource with `allocatable < capacity` produces a resource fault.
  Normal core reservation is reported as `unavailable`, not faulty.
- DRA devices are faulty for `NoSchedule`/`NoExecute` taints, a false `Ready`
  allocated-device condition, or a true binding-failure condition. A `None`
  taint is ignored.
- Unallocated faulty DRA capacity is reported in `faultyCapacity` and is not
  included in `free`.
- A cordoned node is scheduling-disabled but is not faulty solely for being
  cordoned.

## Compatibility and limitations

- DRA support targets `resource.k8s.io/v1` on Kubernetes 1.36+. DRA beta APIs
  are not implemented.
- The view is a scheduling/allocation view. It does not read metrics-server and
  does not report actual runtime utilization.
- DRA shared counters, partitionable-device accounting beyond published
  capacity keys, `DeviceTaintRule` objects not reflected in slices, and
  PodGroup-shared claims are out of scope.
- Device attributes are passed through as raw values; vendor-specific
  interpretation is out of scope.
- The snapshot is made from separate list calls, so it is not transactionally
  consistent during rapid cluster changes.
- If either DRA list fails, DRA data is omitted with a warning rather than
  showing devices as free. Node and pod list failures are fatal.

## Development

```console
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

Tests are fixture-based and do not need a cluster. The optional e2e check runs
against the current kubeconfig and requires a 1.36+ cluster:

```console
KUBECTL_NODES_E2E=1 ./scripts/e2e.sh
```

For a DRA-specific check, point the kubeconfig at a 1.36+ cluster with a DRA
driver and run the same script.

## License

Apache-2.0.
