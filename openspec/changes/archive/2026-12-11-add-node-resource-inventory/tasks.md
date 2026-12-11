# Tasks

## 1. Scaffolding, CLI, and client

- [x] 1.1 Add the dependency set (including `k8s-quantity` 0.8.2 with the `k8s-openapi` feature), Cargo metadata (`rust-version = "1.98"`, edition 2024), and the module skeleton from design.md; verify `cargo check` succeeds.
- [x] 1.2 Implement the clap `Args` (node names, `-o`, `-l`, `--context`, `--kubeconfig`, `--no-dra`, version) plus the minimal `main.rs`/`lib.rs` split; verify `--help` and `--version` output and an invalid `-o` value exiting 2 with `assert_cmd` tests.
- [x] 1.3 Implement kubeconfig/client construction for default `Config::infer()` and explicit `--context`/`--kubeconfig`; verify unit tests load a temporary kubeconfig and return a contextual error for a missing context.

## 2. Quantity arithmetic

- [x] 2.1 Use `k8s_quantity::Quantity` directly: parse with `FromStr` and the `k8s-openapi` conversions, sum with `checked_add`, compute free/unavailable with `checked_sub` and `max(Quantity::from(0))`, and compare with `Ord`; verify unit tests for numeric equality across units, checked arithmetic, clamping, the alignment-limit failure path, and invalid input, and confirm production code never uses panicking `+`/`-`.
- [x] 2.2 Wire canonical quantity strings at the serde boundary with `Quantity::to_string()`/`FromStr`; verify round-trip tests for canonical forms such as `1.5Gi` → `1536Mi`, `1024Mi` → `1Gi`, CPU millicores, counts, and zero, including JSON and YAML re-parsing.

## 3. Normalized model and collection

- [x] 3.1 Define the normalized model and serde contract (node, resource row, DRA device, allocation, fault, warning, `schemaVersion`); verify a JSON and YAML round-trip test preserves all fields.
- [x] 3.2 Implement concurrent collection of nodes and pods, including label selection, positional-name filtering, and the unknown-name error; verify selection/filter unit tests and required-list error handling with `cargo test collect`.
- [x] 3.3 Implement DRA collection of ResourceSlices and ResourceClaims with both-or-none degradation, `--no-dra`, and 404/403/other warning classification; verify unit tests for each warning path and that `--no-dra` makes no DRA calls.

## 4. Classic resource ledger

- [x] 4.1 Implement effective pod-request aggregation for regular containers, sidecars, init peak, overhead, and pod-level requests, excluding terminal and unbound pods; verify unit tests for each formula branch and combined cases.
- [x] 4.2 Implement the per-node resource ledger: union of capacity/allocatable, `pods` count, free/unavailable flooring, overcommit, resource classification, and deterministic ordering; verify unit tests including extended-resource and missing-map cases.
- [x] 4.3 Add a fixture-based classic inventory test using raw Node/Pod JSON decoded into typed objects; verify the expected totals, free values, and overcommit flag.

## 5. DRA inventory and allocation

- [x] 5.1 Implement ResourceSlice indexing: pool grouping, highest-generation selection, slice-count completeness, duplicate-device handling, shared-counter skip, and node/all-nodes/node-selector/per-device scope resolution; verify unit tests for every scope and the incomplete-pool warning.
- [x] 5.2 Implement claim-to-pod correlation through direct references, template-generated claim statuses, and `reservedFor` pod UIDs, plus pending-claim attribution; verify unit tests for each reference path, orphan allocations, and multi-node consumers.
- [x] 5.3 Implement allocation aggregation from `status.allocation.devices.results`, consumed-capacity fallback and over-allocation handling, capacity-less devices, free capacity, and unallocated faulty capacity; verify unit tests for exclusive, shareable, and faulty devices.
- [x] 5.4 Add a fixture-based DRA inventory test with node-local and cluster-wide pools, allocations, pending claims, and taints; verify per-device totals, node separation, and the free/faulty invariant.

## 6. Fault reporting

- [x] 6.1 Implement node and classic resource faults: Ready/pressure/network conditions, missing-Ready behavior, cordon state, and the extended-resource allocatable gap; verify unit tests for each condition and for core reservations not becoming faults.
- [x] 6.2 Implement DRA device faults from `NoSchedule`/`NoExecute` taints, `Ready=False` status conditions, and true binding-failure conditions, ignoring `None` taints; verify unit tests for each fault kind and detail payload.
- [x] 6.3 Add fixture-based fault scenarios (NotReady node, pressure, tainted device, not-ready device, binding failure, benign taint) and verify the fault list, severity, reasons, and one-per-node attribution.

## 7. Rendering and CLI contract

- [x] 7.1 Implement the human table with the documented columns, optional node-fault, cluster-wide-DRA, and pending-claims sections, deterministic ordering, and a blank border style; verify snapshot tests for classic-only, DRA, faulty, and empty cases.
- [x] 7.2 Implement the normalized JSON and YAML renderers with stable field names, canonical quantity strings, sorted map keys, and always-present `clusterWide`/`warnings` sections using `serde-saphyr` for YAML; verify parse-back and snapshot tests for both formats and that `cargo tree -i serde-saphyr` reports a single 2.x version.
- [x] 7.3 Wire output dispatch and the stdout/stderr contract: table and structured output on stdout, human warnings on stderr, machine warnings only in the document, and warnings not changing exit 0; verify `assert_cmd` integration tests for the three formats and warning paths.

## 8. Integration, documentation, and release readiness

- [x] 8.1 Wire `run()` end to end (collect, analyze classic/DRA/faults, render) with a fixture-injectable path for tests; verify an integration test renders a complete inventory without a cluster and that required-data failures exit 1.
- [x] 8.2 Write the README and RBAC example covering install, `kubectl plugin list`, flags, JSON/YAML schema, fault semantics, Kubernetes 1.36 baseline, and limitations; verify `cargo doc --no-deps` succeeds and the documented flags match `--help`.
- [x] 8.3 Add an optional kind/DRA end-to-end script and documentation gated by an environment variable; verify the script passes `bash -n`, then run it manually against a 1.36+ DRA cluster when one is available.
- [x] 8.4 Run the quality gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo build --release`; verify all pass.
- [x] 8.5 Perform the manual acceptance check on a reachable 1.36+ cluster: confirm `kubectl plugin list` discovers the binary, `kubectl nodes` shows the ledger, `kubectl nodes -o json | jq` parses, and `kubectl nodes -o yaml` matches the JSON content.

## Workflow follow-up

- Archive the change after implementation, review, and the manual acceptance check are complete.
- Confirm the archived main spec keeps the `node-inventory` purpose and that the README remains linked from the crate docs.
- Watch `k8s-quantity` 0.8.x patch releases for arithmetic/ordering fixes; 0.8.2 already supplies the traits tracked in [rkubectl/k8s-device-plugin-rs#9](https://github.com/rkubectl/k8s-device-plugin-rs/issues/9).
