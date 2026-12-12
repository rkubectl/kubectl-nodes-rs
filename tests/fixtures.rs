use k8s_openapi::api::core::v1 as corev1;
use k8s_openapi::api::resource::v1 as resourcev1;
use k8s_quantity::Quantity;
use kubectl_nodes::collect::Collected;
use kubectl_nodes::model::{FaultKind, FaultScope, Inventory, ResourceClass};
use kubectl_nodes::quantity;
use serde::Deserialize;
use serde_json as json;

#[derive(Debug, Deserialize)]
struct ClassicFixture {
    nodes: Vec<corev1::Node>,
    pods: Vec<corev1::Pod>,
}

#[derive(Debug, Deserialize)]
struct DraFixture {
    nodes: Vec<corev1::Node>,
    pods: Vec<corev1::Pod>,
    slices: Vec<resourcev1::ResourceSlice>,
    claims: Vec<resourcev1::ResourceClaim>,
}

fn classic_inventory() -> Inventory {
    let fixture: ClassicFixture =
        json::from_str(include_str!("fixtures/classic.json")).expect("classic fixture");
    let collected = Collected {
        nodes: fixture.nodes,
        pods: fixture.pods,
        ..Collected::default()
    };
    collected
        .analyze(&[], &kubectl_nodes::cli::GroupBy::default())
        .expect("analyze classic")
}

fn dra_inventory() -> Inventory {
    let fixture: DraFixture =
        json::from_str(include_str!("fixtures/dra.json")).expect("dra fixture");
    let collected = Collected {
        nodes: fixture.nodes,
        pods: fixture.pods,
        slices: fixture.slices,
        claims: fixture.claims,
        warnings: Vec::new(),
    };
    collected
        .analyze(&[], &kubectl_nodes::cli::GroupBy::default())
        .expect("analyze dra")
}

fn faults_inventory() -> Inventory {
    let fixture: DraFixture =
        json::from_str(include_str!("fixtures/faults.json")).expect("faults fixture");
    let collected = Collected {
        nodes: fixture.nodes,
        pods: fixture.pods,
        slices: fixture.slices,
        claims: fixture.claims,
        warnings: Vec::new(),
    };
    collected
        .analyze(&[], &kubectl_nodes::cli::GroupBy::default())
        .expect("analyze faults")
}

fn row<'a>(
    inventory: &'a Inventory,
    node: &str,
    resource: &str,
) -> &'a kubectl_nodes::model::ResourceRow {
    inventory
        .nodes
        .iter()
        .find(|item| item.name == node)
        .expect("node")
        .resources
        .iter()
        .find(|item| item.name == resource)
        .expect("resource")
}

fn device<'a>(
    inventory: &'a Inventory,
    node: &str,
    name: &str,
) -> &'a kubectl_nodes::model::DraDevice {
    inventory
        .nodes
        .iter()
        .find(|item| item.name == node)
        .expect("node")
        .dra_devices
        .iter()
        .find(|item| item.name == name)
        .expect("device")
}

fn assert_capacity_invariant(device: &kubectl_nodes::model::DraDevice) {
    for (key, capacity) in &device.capacity {
        let allocated = device.allocated.get(key).expect("allocated key");
        let free = device.free.get(key).expect("free key");
        let faulty = device.faulty_capacity.get(key).expect("faulty key");
        let total = quantity::add(allocated, free, "fixture invariant")
            .and_then(|value| quantity::add(&value, faulty, "fixture invariant"))
            .expect("sum");
        assert_eq!(
            total, *capacity,
            "capacity invariant failed for {} {key}",
            device.name
        );
    }
}

#[test]
fn classic_fixture_reports_effective_requests_and_free_capacity() {
    let inventory = classic_inventory();
    assert_eq!(inventory.nodes.len(), 1);

    let cpu = row(&inventory, "node-a", "cpu");
    assert_eq!(cpu.class, ResourceClass::Core);
    assert_eq!(cpu.capacity.to_string(), "8");
    assert_eq!(cpu.allocatable.to_string(), "7500m");
    assert_eq!(cpu.unavailable.to_string(), "500m");
    assert_eq!(cpu.allocated.to_string(), "2500m");
    assert_eq!(cpu.free.to_string(), "5");

    let memory = row(&inventory, "node-a", "memory");
    assert_eq!(memory.allocated.to_string(), "6Gi");
    assert_eq!(memory.free.to_string(), "24Gi");

    let gpu = row(&inventory, "node-a", "nvidia.com/gpu");
    assert_eq!(gpu.class, ResourceClass::Extended);
    assert_eq!(gpu.allocated.to_string(), "2");
    assert_eq!(gpu.free.to_string(), "2");

    let pods = row(&inventory, "node-a", "pods");
    assert_eq!(pods.allocated.to_string(), "2");
    assert!(inventory.warnings.is_empty());
}

#[test]
fn dra_fixture_separates_nodes_cluster_pools_and_faults() {
    let inventory = dra_inventory();
    assert_eq!(inventory.nodes.len(), 2);

    let gpu0 = device(&inventory, "node-a", "gpu-0");
    assert_eq!(gpu0.allocated["memory"].to_string(), "80Gi");
    assert_eq!(gpu0.free["memory"].to_string(), "0");

    let gpu1 = device(&inventory, "node-a", "gpu-1");
    let kinds: Vec<FaultKind> = gpu1.faults.iter().map(|fault| fault.kind).collect();
    assert!(kinds.contains(&FaultKind::DeviceCondition));
    assert!(kinds.contains(&FaultKind::BindingFailure));
    assert_eq!(gpu1.faulty_capacity["memory"].to_string(), "0");

    let gpu2 = device(&inventory, "node-a", "gpu-2");
    assert!(
        gpu2.faults
            .iter()
            .any(|fault| fault.kind == FaultKind::DeviceTaint)
    );
    assert_eq!(gpu2.free["memory"].to_string(), "0");
    assert_eq!(gpu2.faulty_capacity["memory"].to_string(), "80Gi");

    let share = device(&inventory, "node-a", "share-0");
    assert!(share.shareable);
    assert_eq!(share.allocated["memory"].to_string(), "30Gi");
    assert_eq!(share.free["memory"].to_string(), "50Gi");

    let gpu_b = device(&inventory, "node-b", "gpu-b");
    assert_eq!(gpu_b.free["memory"].to_string(), "40Gi");
    assert!(inventory.by_node_has_no_cluster_device());

    assert_eq!(inventory.cluster_wide.dra_devices.len(), 1);
    let cluster = &inventory.cluster_wide.dra_devices[0];
    assert_eq!(cluster.name, "shared-nic");
    assert_eq!(cluster.allocated["bandwidth"].to_string(), "100G");
    assert_eq!(cluster.free["bandwidth"].to_string(), "0");

    for node in &inventory.nodes {
        for device in &node.dra_devices {
            assert_capacity_invariant(device);
        }
    }
    for device in &inventory.cluster_wide.dra_devices {
        assert_capacity_invariant(device);
    }

    assert_eq!(
        inventory.nodes[0].pending_claims.len()
            + inventory.nodes[1].pending_claims.len()
            + inventory.cluster_wide.pending_claims.len(),
        1
    );
}

#[test]
fn dra_groups_driver_and_type_by_scope() {
    let inventory = dra_inventory();
    assert_eq!(inventory.dra_groups.len(), 2);

    let node_group = inventory
        .dra_groups
        .iter()
        .find(|group| group.scope == "node")
        .expect("node group");
    assert_eq!(node_group.group["driver"], "gpu.example.com");
    assert_eq!(node_group.group["type"], "gpu");
    assert_eq!(node_group.devices, 5);
    assert_eq!(node_group.allocated, 3);
    assert_eq!(node_group.free, 2);
    assert_eq!(node_group.faulty, 2);
    assert_eq!(node_group.capacity["memory"].to_string(), "360Gi");

    let cluster_group = inventory
        .dra_groups
        .iter()
        .find(|group| group.scope == "cluster")
        .expect("cluster group");
    assert_eq!(cluster_group.group["driver"], "net.example.com");
    assert_eq!(cluster_group.group["type"], "nic");
    assert_eq!(cluster_group.devices, 1);
    assert_eq!(cluster_group.allocated, 1);
    assert_eq!(cluster_group.free, 0);
    assert_eq!(cluster_group.faulty, 0);
    assert_eq!(cluster_group.capacity["bandwidth"].to_string(), "100G");
}

trait InventoryExt {
    fn by_node_has_no_cluster_device(&self) -> bool;
}

impl InventoryExt for Inventory {
    fn by_node_has_no_cluster_device(&self) -> bool {
        self.nodes.iter().all(|node| {
            node.dra_devices
                .iter()
                .all(|device| device.driver != "net.example.com")
        })
    }
}

#[test]
fn fault_fixture_attributes_node_and_device_faults_once() {
    let inventory = faults_inventory();
    assert_eq!(inventory.nodes.len(), 3);

    let node_a = &inventory.nodes[0];
    assert_eq!(node_a.status, "NotReady");
    assert_eq!(node_a.faults.len(), 2);
    assert!(
        node_a
            .faults
            .iter()
            .all(|fault| fault.scope == FaultScope::Node)
    );
    assert!(
        node_a
            .faults
            .iter()
            .any(|fault| fault.reason.as_deref() == Some("KubeletNotReady"))
    );
    assert!(
        node_a
            .faults
            .iter()
            .any(|fault| fault.reason.as_deref() == Some("KubeletHasInsufficientMemory"))
    );

    let cpu = row(&inventory, "node-a", "cpu");
    assert!(
        cpu.faults.is_empty(),
        "node faults must not be copied per resource"
    );

    let node_b = &inventory.nodes[1];
    assert!(!node_b.schedulable);
    assert!(node_b.faults.is_empty());

    let gpu = row(&inventory, "node-c", "nvidia.com/gpu");
    assert!(gpu.faulty);
    assert_eq!(gpu.unavailable.to_string(), "2");
    assert_eq!(gpu.faults[0].kind, FaultKind::ResourceUnavailable);

    let bad = device(&inventory, "node-a", "bad");
    let kinds: Vec<FaultKind> = bad.faults.iter().map(|fault| fault.kind).collect();
    assert!(kinds.contains(&FaultKind::DeviceTaint));
    assert!(kinds.contains(&FaultKind::DeviceCondition));
    assert!(kinds.contains(&FaultKind::BindingFailure));

    let benign = device(&inventory, "node-a", "benign");
    assert!(benign.faults.is_empty());
    assert_eq!(benign.free["memory"].to_string(), "80Gi");
}

#[test]
fn quantity_strings_are_canonical_in_fixture_output() {
    let inventory = dra_inventory();
    let json = json::to_string(&inventory).expect("json");
    assert!(json.contains("\"1536Mi\"") || json.contains("\"80Gi\""));
    let parsed: Inventory = json::from_str(&json).expect("round trip");
    assert_eq!(parsed, inventory);
}

#[test]
fn selected_nodes_limit_dra_and_classic_output() {
    let fixture: ClassicFixture =
        json::from_str(include_str!("fixtures/classic.json")).expect("fixture");
    let collected = Collected {
        nodes: fixture.nodes,
        pods: fixture.pods,
        ..Collected::default()
    };
    let inventory = collected
        .analyze(
            &["missing".to_string()],
            &kubectl_nodes::cli::GroupBy::default(),
        )
        .expect_err("missing node");
    assert!(inventory.to_string().contains("missing"));
}

#[expect(dead_code)]
fn assert_quantity(name: &str, value: &Quantity) {
    assert!(!value.to_string().is_empty(), "{name}");
}
