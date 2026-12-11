# Design

## Context

The repository is a fresh Cargo package named `kubectl-nodes` (edition 2024, hello-world `src/main.rs`, no dependencies) with an initialized OpenSpec project. The tool must be a kubectl plugin: an executable named `kubectl-nodes` on `PATH`, invoked as `kubectl nodes`.

The runtime target is Kubernetes 1.36+, where DRA `resource.k8s.io/v1` is GA and the fault signals this tool depends on are enabled by default: device taints are beta in 1.36, ResourceClaim device status is beta/default, and binding conditions are beta. On 1.34/1.35 the same `v1` endpoints exist, but taints and binding conditions are alpha and normally disabled, so those clusters are best-effort only. The client is built against the 1.36 schema; 1.37/1.38 servers are compatible because `v1` objects are additive and unknown fields are ignored.

Relevant API facts used below:

- `Node.status.capacity` / `allocatable` are `map[string]Quantity`; `Node.status.conditions` carries `Ready`, pressure, and network conditions; `Node.spec.unschedulable` marks a cordon.
- `Pod.spec.nodeName` binds a pod to a node; effective requests follow the scheduler's `PodRequests` aggregation (regular + sidecar + init peak + overhead + pod-level requests).
- `ResourceSlice` publishes a pool generation, a pool slice count, node scope (`nodeName`, per-device node selection, `allNodes`, or `nodeSelector`), and devices with attributes, capacity, and optional taints.
- `ResourceClaim.status.allocation.devices.results[]` records allocated devices and, for shareable devices, `consumedCapacity`; `status.devices[]` carries driver-reported conditions (notably `Ready`); `status.reservedFor[]` identifies consuming pods by UID.
- Pods reference claims directly (`spec.resourceClaims[].resourceClaimName`) or through generated template claims (`status.resourceClaimStatuses[].resourceClaimName`).

## Goals / Non-Goals

**Goals:**

- Build one normalized snapshot from a bounded set of cluster-wide list calls, with no per-node API fan-out.
- Keep collection, analysis, and rendering separate so the ledger math is pure and fixture-testable.
- Make the scheduling ledger exact: capacity, allocatable, effective pod requests, DRA allocation, free, and unallocated faulty capacity.
- Produce a stable machine contract and a compact, deterministic human table.
- Treat DRA as optional data: missing or unreadable DRA degrades to classic inventory with explicit warnings.

**Non-Goals:**

- DRA beta APIs (`v1beta1`/`v1beta2`) or dynamic version negotiation.
- Actual runtime usage from metrics-server or kubelet; this is a scheduling/allocation view, not utilization.
- DRA shared counters, counter sets, and partitionable-device accounting beyond the per-device capacity keys already published.
- Applying `DeviceTaintRule` objects that are not reflected in `ResourceSlice` device taints.
- PodGroup-shared claims, historical snapshots, watch mode, web UI, cost reporting, or multi-cluster aggregation.
- Interpreting vendor-specific device attributes; they are passed through raw.
- Creating or updating any cluster object, including RBAC resources.

## Decisions

### 1. CLI shape and plugin discovery

Use a clap-derive CLI on a binary named `kubectl-nodes`, with cargo package name `kubectl-nodes`. Cargo's default `src/main.rs` binary already produces that name, so no `[[bin]]` override is needed. Kubectl discovers it through `$PATH`; `kubectl plugin list` is the installation check.

```
kubectl nodes [NODE...]
  -o, --output <table|json|yaml>   default: table
  -l, --selector <SELECTOR>        node label selector
      --context <CONTEXT>          kubeconfig context
      --kubeconfig <PATH>          kubeconfig file
      --no-dra                     skip all DRA API calls
  -h, --help
  -V, --version
```

- Node names are positional, matching `kubectl get nodes NAME...`. Names and `--selector` combine: the API applies the selector, then names filter the result; an unknown requested name is an error.
- `-o` is limited to `table`, `json`, and `yaml`. An unsupported value is a usage error (exit 2).
- No namespace flag: nodes are cluster-scoped, pods and claims are read across all namespaces.
- clap handles `--help`/`--version` and usage errors; the application maps its own failures to exit 1.

Alternative considered: a subcommand under an existing kubectl plugin or a shell wrapper. Rejected because a single standalone binary is the simplest distribution unit and matches kubectl plugin conventions.

### 2. Client stack and supported baseline

Dependencies:

```toml
kube = "5.3"
k8s-openapi = { version = "0.29", features = ["v1_36"] }
k8s-quantity = { version = "0.8.2", features = ["k8s-openapi"] }
tokio = { version = "1", features = ["macros", "rt"] }
clap = { version = "4", features = ["derive"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
serde-saphyr = "2"
tabled = "0.22"
thiserror = "2"
anyhow = "1"
```

`serde-saphyr` is deliberately aligned with kube: `kube-client` 5.3 uses `serde-saphyr` 2.x for kubeconfig and exec-credential parsing. Declaring `serde-saphyr = "2"` reuses the same resolved version instead of introducing a second YAML implementation, and it keeps YAML scalar/boolean handling consistent with the kubeconfig parser. Do not bump to `serde-saphyr` 3.x ahead of kube; that would link two YAML stacks with different behavior.

`kube` 5.3 requires Rust 1.95, but `k8s-quantity` 0.8.2 requires Rust 1.98, so the crate declares `rust-version = "1.98"`. The binary uses a current-thread Tokio runtime; the workload is a handful of concurrent I/O calls, so a multi-thread runtime adds no value.

Pin `k8s-openapi` to `v1_36`, not `v1_37`: compiling against the minimum supported schema prevents the implementation from silently depending on a 1.37-only field, while 1.37/1.38 servers still decode into the 1.36 structs because unknown fields are ignored. If a future feature needs a newer field, the feature flag and baseline are bumped deliberately.

Use the typed APIs rather than `DynamicObject`:

- `Api::<Node>::all(client)`
- `Api::<Pod>::all(client)` (all namespaces)
- `Api::<ResourceSlice>::all(client)`
- `Api::<ResourceClaim>::all(client)` (all namespaces)

Typed structs remove handwritten JSON mapping and make optional DRA fields explicit. The alternative, dynamic clients keyed by GVK, would support DRA betas but is out of scope and adds discovery and version-conversion code for no benefit on 1.36+.

Configuration uses `Config::infer()` when no flags are supplied, and `KubeConfigOptions` plus `Config::from_custom_kubeconfig` when `--context` or `--kubeconfig` is set. `Config::infer()` also covers in-cluster service-account usage.

### 3. Pipeline and module layout

```
collect -> analyze -> render
```

- **Collect** performs four list calls concurrently (`tokio::try_join!`) and returns the raw Kubernetes objects plus warnings. DRA is skipped entirely with `--no-dra`.
- **Analyze** turns objects into `ClusterInventory` using pure functions: classic ledger, DRA indexing/correlation, fault extraction. No network access.
- **Render** consumes `ClusterInventory` and produces the table or the structured document.

Module layout (small project, flat modules rather than deep nesting):

```
src/main.rs              entry point, runtime, exit-code mapping
src/lib.rs               run(), module wiring, re-exports
src/cli.rs               clap Args, OutputFormat
src/client.rs            kubeconfig/client construction
src/collect.rs           concurrent list calls, DRA availability warnings
src/model.rs             normalized inventory types + serde contract
src/quantity.rs          k8s-quantity helpers: checked sums, clamped diffs, serde bridge
src/classic.rs           pod request aggregation and classic ledger
src/dra.rs               slice indexing, generation checks, claim correlation
src/faults.rs            node, resource, and device fault extraction
src/render/mod.rs        dispatch by OutputFormat
src/render/table.rs      human table sections
src/render/structured.rs JSON/YAML serialization
```

`main.rs` stays minimal: parse, call `kubectl_nodes::run`, print errors to stderr, and map to `ExitCode`. This keeps `cargo test` and future library reuse independent of process exit behavior.

A snapshot is not transactionally consistent: the four lists are separate API reads. The design accepts this; the alternative (a watch cache or server-side aggregation) is disproportionate for a CLI.

### 4. Quantity parsing and arithmetic

`k8s-openapi`'s `Quantity` is only a string. `k8s_quantity::Quantity` 0.8.2 is the internal quantity type and the API-boundary conversion, with the crate's `k8s-openapi` feature enabled so `TryFrom<&k8s_openapi::Quantity>` can be used directly. `FromStr` handles string inputs.

`k8s-quantity` 0.8.2 supplies the operations the ledger needs:

- `Ord`/`PartialOrd` compare numeric values independently of units or spelling.
- `checked_add`/`checked_sub` perform exact arithmetic.
- `Display`/`to_string()` emit canonical Kubernetes wire strings.
- `Default` is zero, and `Quantity::from(0)` is the zero value used for clamping.

Use checked arithmetic rather than `+`/`-`: the operators panic when two nonzero operands differ by more than 10,000 decimal places. The ledger maps `None` from `checked_add`/`checked_sub` to a contextual error and never uses the panicking operators in production paths.

Sums start at `Quantity::default()` and fold with `checked_add`. Free and unavailable amounts use `checked_sub` followed by `max(Quantity::from(0))`; overcommit is `allocated > allocatable`. Quantities are stored as `k8s_quantity::Quantity` internally. At the serde boundary they are emitted with `to_string()` and parsed with `FromStr`, via small `serialize_with`/`deserialize_with` helpers; no custom formatter or arithmetic wrapper is needed.

`Display` preserves the notation family chosen by parsing or by the left operand of arithmetic, while canonicalizing the value (`1.5Gi` → `1536Mi`, `1024Mi` → `1Gi`, `1000m` → `1`). Mixed-notation sums can therefore render in decimal form (for example, a binary-plus-decimal memory sum), which is still a valid Kubernetes quantity. If resource-specific presentation becomes important, it can be added at the render layer using `From<Quantity> for BigDecimal`; it is not part of the ledger type.

**Version note.** `k8s-quantity` 0.8.2 implements the arithmetic and ordering functionality requested in [rkubectl/k8s-device-plugin-rs#9](https://github.com/rkubectl/k8s-device-plugin-rs/issues/9). Pin 0.8.2 or newer 0.8.x; no compatibility shim is needed.

### 5. Classic ledger and pod-request aggregation

For every node, build the union of resource names from `capacity` and `allocatable`. Missing allocatable falls back to capacity (the API default); missing capacity is treated as zero. Each row carries capacity, allocatable, unavailable (`capacity − allocatable`, floored at zero), allocated, free (`allocatable − allocated`, floored at zero), and an overcommit flag when allocated exceeds allocatable.

Effective pod requests are computed per pod, then summed over pods where `spec.nodeName == node` and phase is not `Succeeded` or `Failed`:

```
total      = sum(regular container requests)
sidecars   = 0
init_peak  = 0
for init in spec.initContainers in order:
    if init.restartPolicy == Always:        # sidecar
        total += init.requests
        sidecars += init.requests
    else:
        init_peak = max(init_peak, init.requests + sidecars)
total = max(total, init_peak)

if pod-level requests are set:
    for r in {cpu, memory, hugepages-*}:
        total[r] = pod-level request[r]   # replace, not max

total += spec.overhead
```

This mirrors Kubernetes' `PodRequests`/`AggregateContainerRequests`: sidecars add to the running total, non-restartable init containers count at their peak with only the sidecars started before them, and pod-level requests replace container-derived values for the supported resources. Overhead is added once at the end.

`pods` allocation is the count of included pods, not a quantity sum. Requested resources absent from the node's maps are ignored and produce a `request-resource-not-on-node` warning rather than an invented row.

Resource classification for output and fault inference:

- `core`: `cpu`, `memory`, `ephemeral-storage`, `pods`
- `hugepage`: names beginning `hugepages-`
- `extended`: names containing `/`
- `other`: remaining bare names (for example `attachable-volumes-*`)

Only extended resources participate in the capacity/allocatable gap fault heuristic. Core reservation below allocatable is normal and is reported as `unavailable`, not faulty.

The ledger is a scheduling view. It deliberately uses spec requests, not `pod.status.containerStatuses[].allocatedResources` or actual cgroup usage, so it matches what the scheduler considers consumed. In-place resize status and DRA-driven node-allocatable overhead mapping are out of scope and documented as limitations.

### 6. DRA slice indexing and node attribution

Collect all ResourceSlices, then group by `(driver, pool.name)`. For each pool:

1. Choose the highest `pool.generation`.
2. Keep only slices at that generation.
3. Compare the observed slice count with `pool.resourceSliceCount`. Any mismatch emits `dra-incomplete-pool` and excludes the pool from totals; showing a partial pool would understate capacity.
4. Merge devices into a map keyed by `(driver, pool, device.name)`. Duplicate device names in a pool emit `dra-duplicate-device` and keep the lexicographically first slice's definition.
5. Skip slices whose `spec.devices` is absent (shared-counter-only slices) and emit `dra-shared-counters-unsupported`.

Device scope is resolved in this order:

1. `ResourceSlice.spec.nodeName` → that node.
2. Else `spec.perDeviceNodeSelection` and `Device.nodeName` → that node.
3. Else `spec.allNodes` or `Device.allNodes` → cluster-wide.
4. Else `spec.nodeSelector` or `Device.nodeSelector` → cluster-wide.
5. Else → cluster-wide with `dra-unattributed-device`.

Cluster-wide devices are never added to a node's totals. They live in the top-level `clusterWide.draDevices` section with an availability descriptor. A slice that sets both a slice node name and per-device selection is invalid; the slice node wins and a warning is emitted.

Device capacity is the map of capacity keys to quantities. A device with no capacity keys is treated as one countable unit for total/allocated/free purposes. Attributes are preserved as a raw map in machine output (native JSON values); they do not affect arithmetic.

### 7. DRA claim correlation and allocation

Build two indexes before processing claims:

- **Pod index**: UID → `(namespace, name, node)`.
- **Claim reference index**: `(namespace, claim_name)` → consuming pods, populated from:
  - `Pod.spec.resourceClaims[].resourceClaimName` (direct claim);
  - `Pod.status.resourceClaimStatuses[].resourceClaimName` (template-generated claim);
  - `ResourceClaim.status.reservedFor[]` entries whose `resource` is `pods`, resolved through the pod UID.

For each ResourceClaim:

- If `status.allocation` is absent, the claim is **pending**. Attach it to a node when all referenced pods share one node; otherwise report it in the cluster-wide pending list. Pending claims never consume device capacity.
- Otherwise iterate `allocation.devices.results[]`:
  - Resolve the device by `(driver, pool, device)` against the slice index. If not found, emit `dra-unknown-device` and keep the allocation for diagnostics but do not attribute capacity.
  - Attribute the allocation to the slice device's node, or to the cluster-wide section. The consuming pod's node is informational; it must not override a node-local slice's node. A mismatch between a node-local device and a consuming pod on another node emits `dra-cross-node-consumer`.
  - Capacity consumption:
    - If `consumedCapacity` is present, use it.
    - Else if the device allows multiple allocations, the API default is the full capacity for each unspecified capacity key; use that and emit `dra-missing-consumed-capacity`.
    - Else the exclusive allocation consumes the full capacity.
  - Record claim reference, request name, share ID, consuming pods, and consumed capacity.
- `allocation.nodeSelector` is preserved for cluster-wide availability diagnostics; it does not change per-node attribution.
- A claim with an allocation but no device results emits `dra-claim-no-devices` and contributes no capacity.

Per-device aggregation:

- `allocated[key] = sum(consumed[key])` across allocation records.
- A healthy device's `free[key] = max(capacity[key] − allocated[key], 0)`.
- A faulty device's free capacity is zero: the unallocated portion is unusable, so it is reported as `faultyCapacity[key] = max(capacity[key] − allocated[key], 0)` instead. This keeps the ledger consistent: `capacity = allocated + free + faultyCapacity` for the normal case.
- Over-allocation emits `dra-overallocated` and floors free at zero.
- For capacity-less devices, total is one unit, allocated is one if any share exists, free is one otherwise (zero if faulty).

`claim.status.devices[]` is indexed by `(driver, pool, device, shareID)` so conditions can be joined to the matching allocation result. Exclusive allocations usually have no share ID; shareable allocations are matched by the share ID when present.

Complexity is linear in pods, claims, allocations, and devices. The design intentionally does not call the API per claim or per node.

### 8. Fault model and faulty capacity

A single `Fault` type is used across scopes:

```rust
struct Fault {
    scope: FaultScope,   // node | resource | device | claim
    kind: FaultKind,     // node-condition | resource-unavailable | device-taint | device-condition | binding-failure
    reason: Option<String>,
    message: Option<String>,
    severity: Severity,  // critical | warning
    detail: FaultDetail, // condition or taint detail, serialized verbatim
}
```

Node faults:

- `Ready=False` → `NotReady`, critical; `Ready=Unknown` → `Unknown`, critical; a missing `Ready` condition → `Unknown`, warning.
- `MemoryPressure=True`, `DiskPressure=True`, `PIDPressure=True`, `NetworkUnavailable=True` → warning faults with reason/message.
- `spec.unschedulable=true` is **not** a fault; it sets `schedulable=false` and the table shows the node as cordoned.
- Node faults are attached to the node only. They are not copied onto every resource row, which is why the human output has a separate node-fault section.

Resource faults:

- For an extended resource with `allocatable < capacity`, the gap is `ResourceUnavailable` with severity warning and reason `allocatable below capacity`; the node condition reason is appended when a related node fault exists.
- Core and hugepage gaps are `unavailable` only, never faults.
- Overcommit (`allocated > allocatable`) is flagged on the row and in the table reason, but is not a fault.

DRA device faults:

- Any device taint with effect `NoSchedule` or `NoExecute` → `DeviceTaint`; `None` is ignored.
- `Ready=False` in the matching allocated-device status → `DeviceCondition`.
- A binding-failure condition named in `allocation.devices.results[].bindingFailureConditions` whose matching status condition is `True` → `BindingFailure`.
- Taints are evaluated regardless of allocation. A tolerated taint is still reported because the device is objectively tainted; the fault detail makes the effect and taint value visible.
- Faults on a shareable device are aggregated at device level; detail includes the claim and share ID when applicable.

The table's `FAULTY` cell is `Yes` when the row has any fault, `-` otherwise. Reasons are summarized in the row; node faults are in their own section.

### 9. Output contract

**Human table.** Default output is a bordered-free table with the columns:

```
NODE  STATUS  RESOURCE  CLASS  TOTAL  ALLOCATABLE  UNAVAILABLE  ALLOCATED  FREE  FAULTY  REASON
```

- `RESOURCE` is the resource name for classic rows and `driver/pool/device` for DRA rows.
- `CLASS` is `core`, `hugepage`, `extended`, `other`, or `dra`.
- DRA rows show `-` for `ALLOCATABLE` and `UNAVAILABLE`.
- `STATUS` is `Ready`, `NotReady`, or `Unknown`; cordoned nodes are suffixed `(cordoned)`.
- Capacity maps with multiple keys (DRA) are rendered as `key=value` pairs joined by spaces.
- Empty cells are `-`. No ANSI escapes, colors, or terminal-width detection are used; long values are not truncated.
- After the main table, optional sections appear only when non-empty:
  - `NODE FAULTS` (`NODE`, `REASON`) — one row per node fault, so node reasons are not repeated per resource row.
  - `CLUSTER-WIDE DRA` (`DRIVER`, `POOL`, `DEVICE`, `TOTAL`, `ALLOCATED`, `FREE`, `FAULTY`, `REASON`).
  - `PENDING DRA CLAIMS` (`SCOPE`, `NAMESPACE`, `CLAIM`, `NODE`, `RESERVED FOR`).
- If a selector matches no nodes, print `No nodes found.` to stderr and exit 0. If an explicit node name is missing, exit 1.
- Human warnings are printed to stderr as `warning: <code>: <message>`; stdout remains the table only.

Ordering is deterministic:

- nodes by name;
- classic resources: `cpu`, `memory`, `ephemeral-storage`, `pods`, hugepages lexicographic, then remaining names lexicographic;
- DRA devices by driver, pool, device;
- faults by scope, kind, reason;
- warnings by code, message;
- cluster-wide pools by driver, pool.

**Machine document.** `-o json` and `-o yaml` emit one document on stdout with no other stdout text:

```json
{
  "schemaVersion": "v1alpha1",
  "nodes": [
    {
      "name": "node-a",
      "uid": "...",
      "status": "Ready",
      "schedulable": true,
      "conditions": [
        {"type": "Ready", "status": "True", "reason": "KubeletReady",
         "message": "...", "lastTransitionTime": "2026-12-11T09:00:00Z"}
      ],
      "faults": [],
      "resources": [
        {
          "name": "cpu",
          "class": "core",
          "capacity": "16",
          "allocatable": "16",
          "unavailable": "0",
          "allocated": "4250m",
          "free": "11750m",
          "overcommitted": false,
          "faulty": false,
          "faults": []
        }
      ],
      "draDevices": [
        {
          "driver": "gpu.example.com",
          "pool": "gpu-pool",
          "name": "gpu-0",
          "capacity": {"memory": "80Gi"},
          "allocated": {"memory": "80Gi"},
          "free": {"memory": "0"},
          "faultyCapacity": {"memory": "0"},
          "shareable": false,
          "attributes": {"productName": "H100"},
          "allocations": [
            {
              "claim": {"namespace": "ml", "name": "train-gpu", "uid": "..."},
              "request": "gpu",
              "shareId": null,
              "consumed": {"memory": "80Gi"},
              "pods": [{"namespace": "ml", "name": "train-0", "uid": "...", "node": "node-a"}]
            }
          ],
          "faults": []
        }
      ],
      "pendingClaims": []
    }
  ],
  "clusterWide": {
    "draDevices": [],
    "pendingClaims": []
  },
  "warnings": []
}
```

- Quantities are strings in canonical form; capacity maps are objects with sorted keys.
- DRA cluster-wide devices additionally carry `"availability": {"kind": "allNodes"}` or `{"kind": "nodeSelector", "selector": {...}}`.
- Fault objects carry `scope`, `kind`, `reason`, `message`, `severity`, and a `detail` object holding the source condition or taint.
- `clusterWide` and `warnings` are always present, even when empty, so consumers get a stable shape.
- `schemaVersion` starts at `v1alpha1`; incompatible changes require a version bump.
- JSON is pretty-printed with a trailing newline; YAML is serialized with `serde_saphyr::to_string` on the same serde types, using the same YAML stack as kube's kubeconfig parsing.
- Machine mode does not write warnings to stderr; fatal errors still go to stderr.

The table is a presentation convenience; the structured document is the automation contract. Formatting code has no knowledge of Kubernetes APIs beyond the normalized model.

### 10. Error handling and partial availability

- **Required data**: nodes and pods. If either list fails, the command fails with exit 1 and prints the operation (`list nodes` / `list pods`) and the API error to stderr. It does not print a misleading partial inventory.
- **Optional data**: ResourceSlices and ResourceClaims. Both are required for a trustworthy DRA ledger. If either list fails, DRA is omitted entirely and one warning is emitted:
  - 404 → `dra-unavailable` (hint: DRA requires Kubernetes 1.34+, supported baseline 1.36+);
  - 403 → `dra-forbidden` (hint: RBAC needs `list` on `resourceslices` and `resourceclaims`);
  - other → `dra-collection-failed`.
  Showing device totals while allocation data is unavailable would falsely mark allocated devices as free, so partial DRA is worse than no DRA.
- **`--no-dra`** skips both DRA calls and emits no DRA warning.
- **Context/config errors** (unreadable kubeconfig, no context, auth failure on client construction) are fatal.
- **Warnings** are non-fatal; exit stays 0. They are carried in the structured document and printed to stderr in table mode.
- **Exit codes**: 0 success (including warnings), 1 runtime/API failure, 2 clap usage error. A broken stdout pipe (`| head`) is treated as success.
- **Quantity parse errors** are fatal for the affected collection because the API contract guarantees valid quantities; hiding a malformed value would corrupt the ledger. Error text includes the resource and raw value.

Errors use `thiserror` for domain variants in the library and `anyhow` context at the CLI boundary. User-facing messages are lowercase, actionable, and name the failed operation.

### 11. Security and RBAC

The tool is read-only by construction: it contains no create/update/patch/delete calls and no exec/attach calls. It reads:

```yaml
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata:
  name: kubectl-nodes-reader
rules:
  - apiGroups: [""]
    resources: ["nodes", "pods"]
    verbs: ["list"]
  - apiGroups: ["resource.k8s.io"]
    resources: ["resourceslices", "resourceclaims"]
    verbs: ["list"]
```

`list` is sufficient; the code does not need `get`. Pod data is used only for names, UIDs, node binding, claims, and resource requests; no container env, secrets, or volume contents are read or logged. Kubeconfig contents and tokens are never printed. The tool does not install the ClusterRole; the README shows it for users to apply.

### 12. Testing strategy

- **Unit tests** (`#[cfg(test)]` in each module):
  - quantity parsing, formatting, addition, subtraction, clamping, overflow, invalid input;
  - classic aggregation: regular only, init peak, sidecar before/after init, combined init+sidecar, overhead, pod-level requests, terminal exclusion, unbound exclusion, multiple pods, `pods` count;
  - DRA indexing: generation selection, incomplete pool exclusion, duplicate device, per-device node selection, all-nodes/node-selector scope, capacity-less device;
  - DRA correlation: direct claim, template-generated claim, reservedFor mapping, exclusive allocation, shareable consumed capacity, missing consumed capacity fallback, pending claim, orphan allocation, cross-node consumer warning;
  - faults: node conditions, cordon, missing Ready, extended gap, core reservation, taint effects, `None` taint, Ready=false, binding failure;
  - inventory: free/faulty capacity invariant, overcommit, sorting.
- **Fixture tests**: raw Node/Pod/ResourceSlice/ResourceClaim JSON files under `tests/fixtures/`, decoded into typed objects. This exercises the serde boundary and lets scenarios be added without a cluster. Analysis functions take object vectors, not a client, so no HTTP mock is needed.
- **Snapshot tests** for the table, JSON, and YAML using `insta` (or committed golden files). Snapshots cover classic-only, DRA with allocations/faults, cluster-wide DRA, incomplete pool, and empty-cluster cases.
- **CLI tests** with `assert_cmd`: `--help`, `--version`, invalid `-o` (exit 2), unknown flag (exit 2), and a missing/unreachable cluster (exit 1 with a contextual error).
- **Optional end-to-end check**: a kind cluster on 1.36+ with a DRA driver or the existing `dra-validation-advanced-137` context, run manually behind an env flag/documentation. It is not part of `cargo test` so contributors do not need a cluster.
- **Quality gates**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo build --release`.

## Risks / Trade-offs

- **[DRA 1.34/1.35 have no default taints]** → Supported baseline is 1.36+; older clusters degrade to best-effort DRA with missing fault data, documented and warned.
- **[Device taints are still beta in 1.36]** → Treat taints as optional data, tolerate missing/unknown effects, and test against the 1.36 schema; a future stable schema is additive.
- **[Scheduling ledger is not actual usage]** → Document that requests/allocation, not utilization, are shown; metrics remain a non-goal.
- **[Snapshot is not transactional]** → Four independent lists can disagree during transitions; acceptable for a CLI, and warnings/zero floors prevent negative or misleading totals where possible.
- **[Large clusters]** → Four cluster-wide lists are held in memory. Start with single list calls; if this becomes painful, add pagination and a streaming reduction without changing the output contract. The tool never issues per-node calls.
- **[Cluster-wide DRA attribution]** → Kept out of per-node totals to avoid inflating every node; a separate section is less convenient but truthful.
- **[Shared counters and partitionable devices]** → Capacity keys are reported, but counter consumption and MIG-style partitioning are not independently recomputed; documented as a limitation.
- **[DeviceTaintRule not reflected in slices]** → Out of scope; the tool reports the taints the API exposes on the device.
- **[Quantity normalization]** → Values may be rendered in Kubernetes-canonical form rather than the API spelling (for example `1.5Gi` → `1536Mi`); arithmetic is exact and the normalized form is part of the contract.
- **[Quantity notation variance]** → `Display` preserves the notation family, so a mixed-notation sum can render as decimal bytes. The value is still a valid Kubernetes quantity; if readability suffers, add a render-layer formatter rather than changing the ledger type.
- **[YAML stack drift]** → Pin `serde-saphyr` 2.x to match kube 5.3; bump it only when kube does, so Cargo never links two YAML implementations.
- **[k8s-quantity arithmetic panic]** → `Add`/`Sub` panic beyond the 10,000-place alignment limit; use `checked_add`/`checked_sub` everywhere and test the `None` path.
- **[MSRV 1.98]** → `k8s-quantity` raises the floor above kube's 1.95; the local toolchain is 1.102, but CI and release builders must use Rust 1.98 or newer.
- **[DRA partial data]** → Requires both DRA lists; otherwise omits DRA with a warning rather than claiming devices are free.
- **[RBAC breadth]** → Cluster-wide pod and claim listing is required for a whole-cluster inventory; documented with a minimal read-only role.

## Migration Plan

This is a new binary with no cluster-side state, so rollout is additive:

1. Build with `cargo build --release` or install with `cargo install --path .`.
2. Ensure the resulting `kubectl-nodes` binary is on `PATH`; verify with `kubectl plugin list`.
3. Apply the documented read-only ClusterRole/ClusterRoleBinding for the user or service account.
4. Run `kubectl nodes`, then `kubectl nodes -o json` to validate the machine contract.
5. On clusters below 1.36, expect classic inventory plus best-effort/gated DRA data; use `--no-dra` to skip DRA calls entirely.

Rollback is removing the binary and the optional ClusterRole; no cluster objects or state are created by the tool. The `schemaVersion` field allows future output changes to be versioned rather than silently breaking consumers.

## Open Questions

None. The remaining choices (pagination thresholds, additional table columns for device attributes) are deferred without changing the specs, approach, or task breakdown.
