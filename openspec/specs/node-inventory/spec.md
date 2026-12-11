# node-inventory Specification

## Purpose

Give kubectl users one read-only view of per-node classic and DRA resource capacity, allocation, free capacity, and faults, in both human-readable and machine-readable form.

## Requirements

### Requirement: Plugin discovery and read-only access

The tool SHALL be distributed as a `kubectl-nodes` executable so kubectl discovers it as `kubectl nodes`. It SHALL use the active kubeconfig context unless `--context` or `--kubeconfig` is supplied, and it SHALL perform only read operations against the cluster.

#### Scenario: Kubectl discovers the plugin

- **WHEN** a `kubectl-nodes` executable is on `PATH` and the user runs `kubectl nodes`
- **THEN** the plugin runs and prints the node inventory

#### Scenario: Explicit cluster context

- **WHEN** the user supplies `--context` or `--kubeconfig`
- **THEN** the plugin reads nodes, pods, and DRA objects from that context instead of the default

#### Scenario: No cluster mutation

- **WHEN** the plugin collects inventory
- **THEN** it issues only read requests and creates, updates, or deletes no cluster objects

### Requirement: Node targeting

By default the tool SHALL report every node, including nodes that are not Ready. Positional node names SHALL restrict the report to those nodes, and `--selector` SHALL filter nodes by label. A requested node that does not exist SHALL produce an error naming it.

#### Scenario: All nodes by default

- **WHEN** the user runs `kubectl nodes` without node arguments or a selector
- **THEN** every node in the cluster is included

#### Scenario: Selected nodes

- **WHEN** the user passes one or more node names
- **THEN** only those nodes are reported

#### Scenario: Label selector

- **WHEN** the user passes `--selector` with a valid label selector
- **THEN** only nodes matching the selector are reported

#### Scenario: Unknown node

- **WHEN** a positional node name does not exist in the cluster
- **THEN** the command fails with an error that names the missing node

### Requirement: Classic resource ledger

For each selected node, the tool SHALL report every resource in the node's capacity or allocatable maps, including cpu, memory, ephemeral-storage, pods, hugepages, and extended resources. Each row SHALL expose capacity, allocatable, allocated, free, and unavailable amounts.

#### Scenario: Standard node inventory

- **WHEN** a node reports cpu, memory, pods, and `nvidia.com/gpu` in its status
- **THEN** the output contains one row for each of those resources with numeric quantities

#### Scenario: Resource with no allocation

- **WHEN** a reported resource has no pod requests against it
- **THEN** its allocated amount is zero, its free amount equals its allocatable amount, and the row is still shown

#### Scenario: Free capacity never goes negative

- **WHEN** allocated requests exceed a resource's allocatable amount
- **THEN** free is reported as zero and the overcommit is surfaced in the inventory

### Requirement: Effective pod allocation

Classic allocation SHALL equal the sum of effective requests for non-terminal pods bound to the node. Effective requests SHALL follow Kubernetes scheduler semantics for regular containers, sidecars, init containers, pod overhead, and pod-level requests.

#### Scenario: Init containers and sidecars

- **WHEN** a pod has non-restartable init containers and restartable init containers
- **THEN** its effective request uses the init peak plus the sidecar-aware aggregation used by the scheduler

#### Scenario: Pod overhead

- **WHEN** a pod declares `spec.overhead`
- **THEN** that overhead is added once to the pod's effective requests

#### Scenario: Pod-level requests

- **WHEN** a pod declares supported pod-level resource requests
- **THEN** those values replace the container-derived values for those resources

#### Scenario: Finished pods excluded

- **WHEN** a pod on the node is Succeeded or Failed
- **THEN** its requests are not counted as allocated

### Requirement: DRA device inventory

The tool SHALL inventory DRA devices from `resource.k8s.io/v1` ResourceSlices, grouping slices by driver and pool, using only the highest generation, and ignoring incomplete pools with a warning. Node-local devices SHALL be reported on their node with every capacity key.

#### Scenario: Node-local devices

- **WHEN** a ResourceSlice sets a node name and publishes devices with capacity
- **THEN** each device is listed under that node with its capacity keys

#### Scenario: Multiple slices in one pool

- **WHEN** a pool has multiple ResourceSlices and generations
- **THEN** only devices from the highest generation are counted

#### Scenario: Incomplete pool

- **WHEN** the number of observed slices for a pool generation is below the pool's declared slice count
- **THEN** the pool is excluded from totals and a warning is emitted

#### Scenario: Per-device node selection

- **WHEN** a slice selects nodes per device rather than at slice level
- **THEN** each device is attributed to the node named on that device

### Requirement: DRA allocation correlation

The tool SHALL correlate ResourceClaim allocations with consuming pods and nodes. Exclusive allocations SHALL consume the whole device; shareable allocations SHALL consume their reported capacity; claims without an allocation SHALL be reported as pending, not allocated.

#### Scenario: Exclusive device allocation

- **WHEN** an allocated claim reserves a non-shareable device used by a pod on a node
- **THEN** that device is reported as fully allocated on the node with the claim and pod identified

#### Scenario: Shareable device allocation

- **WHEN** a device allows multiple allocations and claims report consumed capacity
- **THEN** allocated and free capacity are computed from the sum of consumed amounts

#### Scenario: Pending claim

- **WHEN** a claim has no allocation result
- **THEN** it is reported as pending and no device capacity is marked allocated for it

#### Scenario: Template-generated claim

- **WHEN** a pod references a ResourceClaim generated from a template
- **THEN** the generated claim is correlated to that pod and its node

### Requirement: DRA device faults

The tool SHALL mark a DRA device faulty for a `NoSchedule` or `NoExecute` taint, a false allocated-device `Ready` condition, or a true binding-failure condition. Each fault SHALL include the taint or condition detail as its reason.

#### Scenario: Tainted device

- **WHEN** a device carries a `NoSchedule` or `NoExecute` taint
- **THEN** the device is reported as faulty with the taint key, value, and effect

#### Scenario: Device not ready

- **WHEN** an allocated device reports a `Ready` condition that is false
- **THEN** the device is reported as faulty with the condition reason and message

#### Scenario: Binding failure

- **WHEN** an allocated device reports a binding-failure condition that is true
- **THEN** the device is reported as faulty with that condition's reason

#### Scenario: Benign taint

- **WHEN** a device carries a taint whose effect is `None`
- **THEN** the taint does not by itself mark the device faulty

#### Scenario: Faulty capacity is not free

- **WHEN** an unallocated DRA device is faulty
- **THEN** its capacity is reported as faulty and is not included in free capacity

### Requirement: Node status and faults

The tool SHALL report node readiness, scheduling state, and faults from `Ready`, `MemoryPressure`, `DiskPressure`, `PIDPressure`, and `NetworkUnavailable` conditions, including reason and message. A cordoned node SHALL be reported as scheduling-disabled but not faulty.

#### Scenario: NotReady node

- **WHEN** a node's `Ready` condition is false or unknown
- **THEN** the node is reported as not ready with the condition reason and message

#### Scenario: Pressure condition

- **WHEN** a node reports `MemoryPressure`, `DiskPressure`, or `PIDPressure` as true
- **THEN** the node is reported faulty with that condition's reason and message

#### Scenario: Cordoned node

- **WHEN** a node is marked unschedulable
- **THEN** it is reported as scheduling-disabled and is not marked faulty solely for that reason

### Requirement: Classic fault attribution

The tool SHALL report a fault only where a source signal exists: node conditions at node scope, DRA taints and conditions at device scope, and an allocatable-below-capacity gap for non-core resources. Core capacity reserved below allocatable SHALL be reported as unavailable, not faulty.

#### Scenario: Extended resource gap

- **WHEN** an extended resource has capacity but a lower allocatable amount
- **THEN** the gap is reported as faulty with a reason when one is available

#### Scenario: Reserved core capacity

- **WHEN** a node's allocatable cpu or memory is lower than capacity because of normal reservation
- **THEN** the difference is reported as unavailable but not as a fault

#### Scenario: Node fault is not duplicated per resource

- **WHEN** a node has a node-level fault
- **THEN** the fault is attributed to the node and does not create a separate resource fault for every row

### Requirement: Cluster-wide DRA pools

Devices from all-nodes or node-selector pools SHALL NOT be added to per-node totals. The tool SHALL report such pools separately with their devices, allocations, free capacity, and faults.

#### Scenario: All-nodes pool

- **WHEN** a ResourceSlice marks its devices as available on all nodes
- **THEN** those devices appear only in the cluster-wide section

#### Scenario: Node-selector pool

- **WHEN** a ResourceSlice selects nodes with a node selector
- **THEN** those devices appear only in the cluster-wide section

#### Scenario: Per-node totals unchanged

- **WHEN** cluster-wide DRA devices exist
- **THEN** no node's per-node totals include them

### Requirement: Human-readable output

Default output SHALL be a human-readable table showing node, status, resource or device, class, total, allocatable, allocated, free, faulty, and reason. Ordering SHALL be deterministic, and node-level faults SHALL be displayed once per node rather than repeated per row.

#### Scenario: Table inventory

- **WHEN** the user runs the plugin without an output flag
- **THEN** stdout contains a table with one row per resource or device and the documented columns

#### Scenario: Deterministic order

- **WHEN** the same cluster state is rendered twice
- **THEN** nodes, resources, devices, and faults appear in the same order

#### Scenario: Node fault displayed once

- **WHEN** a node is not ready
- **THEN** its fault reason is displayed once for that node, not on every resource row

### Requirement: Machine-readable output

`-o json` and `-o yaml` SHALL emit one normalized document on stdout containing nodes, resource rows, DRA devices, faults, cluster-wide pools, and warnings. Quantities SHALL be Kubernetes quantity strings, and no other text SHALL appear on stdout.

#### Scenario: JSON output

- **WHEN** the user passes `-o json`
- **THEN** stdout parses as a single JSON document containing every selected node and its inventory

#### Scenario: YAML output

- **WHEN** the user passes `-o yaml`
- **THEN** stdout parses as a single YAML document with the same content as the JSON form

#### Scenario: Warnings preserved

- **WHEN** collection produced a non-fatal warning
- **THEN** that warning appears in the machine-readable document

### Requirement: DRA availability and failure handling

If DRA v1 is unavailable or not readable, the tool SHALL still produce classic inventory and a warning naming the missing DRA data. `--no-dra` SHALL skip DRA queries. Failure to list nodes or pods SHALL be fatal. The supported baseline SHALL be Kubernetes 1.36 or newer, where DRA v1 and device taints are enabled by default.

#### Scenario: Older best-effort cluster

- **WHEN** the cluster is Kubernetes 1.34 or 1.35 but serves DRA v1
- **THEN** classic inventory still works and DRA data is reported on a best-effort basis

#### Scenario: DRA API absent

- **WHEN** the cluster does not serve `resource.k8s.io/v1`
- **THEN** classic inventory is printed and a warning explains that DRA data is unavailable

#### Scenario: DRA access forbidden

- **WHEN** the caller cannot list ResourceSlices or ResourceClaims
- **THEN** classic inventory is printed and a warning explains the missing DRA data

#### Scenario: DRA disabled by flag

- **WHEN** the user passes `--no-dra`
- **THEN** no DRA API requests are made and no DRA warning is emitted

#### Scenario: Required data unavailable

- **WHEN** nodes or pods cannot be listed
- **THEN** the command fails rather than printing a partial inventory as success

### Requirement: Exit status and diagnostics

The tool SHALL exit 0 on success, including partial DRA warnings; 1 on runtime or API failure; and 2 on invalid usage. Fatal errors SHALL be written to stderr with the operation that failed.

#### Scenario: Partial success

- **WHEN** classic inventory succeeds but DRA data is unavailable
- **THEN** the command exits 0

#### Scenario: Runtime failure

- **WHEN** a required Kubernetes API request fails
- **THEN** the command exits 1 and explains the failed operation on stderr

#### Scenario: Invalid usage

- **WHEN** the user supplies an unknown flag or an unsupported output format
- **THEN** the command exits 2 with a usage error
