//! Normalized inventory model and machine-readable schema.

use super::*;

pub const SCHEMA_VERSION: &str = "v1alpha1";

/// The complete machine-readable inventory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    pub schema_version: String,
    pub nodes: Vec<NodeInventory>,
    pub cluster_wide: ClusterWide,
    pub dra_groups: Vec<DraGroup>,
    pub warnings: Vec<Warning>,
}

impl Inventory {
    pub fn new(
        nodes: Vec<NodeInventory>,
        cluster_wide: ClusterWide,
        warnings: Vec<Warning>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION.to_string(),
            nodes,
            cluster_wide,
            dra_groups: Vec::new(),
            warnings,
        }
    }

    pub fn with_dra_groups(mut self, dra_groups: Vec<DraGroup>) -> Self {
        self.dra_groups = dra_groups;
        self
    }
}

/// Aggregated DRA devices for one grouping key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraGroup {
    /// `node` for node-local devices, `cluster` for cluster-wide devices.
    pub scope: String,
    /// Group-key name to value, for example `{"driver": "gpu.nvidia.com", "type": "gpu"}`.
    pub group: BTreeMap<String, String>,
    pub devices: usize,
    pub allocated: usize,
    pub free: usize,
    pub faulty: usize,
    #[serde(with = "quantity::wire_map")]
    pub capacity: BTreeMap<String, Quantity>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClusterWide {
    pub dra_devices: Vec<DraDevice>,
    pub pending_claims: Vec<PendingClaim>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeInventory {
    pub name: String,
    pub uid: String,
    pub status: String,
    pub schedulable: bool,
    pub conditions: Vec<NodeConditionInfo>,
    pub faults: Vec<Fault>,
    pub resources: Vec<ResourceRow>,
    pub dra_devices: Vec<DraDevice>,
    pub pending_claims: Vec<PendingClaim>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeConditionInfo {
    #[serde(rename = "type")]
    pub type_: String,
    pub status: String,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub last_transition_time: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceRow {
    pub name: String,
    pub class: ResourceClass,
    #[serde(with = "quantity::wire")]
    pub capacity: Quantity,
    #[serde(with = "quantity::wire")]
    pub allocatable: Quantity,
    #[serde(with = "quantity::wire")]
    pub unavailable: Quantity,
    #[serde(with = "quantity::wire")]
    pub allocated: Quantity,
    #[serde(with = "quantity::wire")]
    pub free: Quantity,
    pub overcommitted: bool,
    pub faulty: bool,
    pub faults: Vec<Fault>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceClass {
    Core,
    Hugepage,
    Extended,
    Other,
    Dra,
}

impl ResourceClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Hugepage => "hugepage",
            Self::Extended => "extended",
            Self::Other => "other",
            Self::Dra => "dra",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraDevice {
    pub driver: String,
    pub pool: String,
    pub name: String,
    #[serde(with = "quantity::wire_map")]
    pub capacity: BTreeMap<String, Quantity>,
    #[serde(with = "quantity::wire_map")]
    pub allocated: BTreeMap<String, Quantity>,
    #[serde(with = "quantity::wire_map")]
    pub free: BTreeMap<String, Quantity>,
    #[serde(with = "quantity::wire_map")]
    pub faulty_capacity: BTreeMap<String, Quantity>,
    pub shareable: bool,
    pub attributes: BTreeMap<String, json::Value>,
    pub allocations: Vec<DraAllocation>,
    pub faults: Vec<Fault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub availability: Option<Availability>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraAllocation {
    pub claim: ObjectRef,
    pub request: String,
    pub share_id: Option<String>,
    #[serde(with = "quantity::wire_map")]
    pub consumed: BTreeMap<String, Quantity>,
    pub pods: Vec<PodRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingClaim {
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub node: Option<String>,
    pub reserved_for: Vec<PodRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectRef {
    pub namespace: String,
    pub name: String,
    pub uid: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodRef {
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub node: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    pub kind: AvailabilityKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AvailabilityKind {
    AllNodes,
    NodeSelector,
    Unattributed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fault {
    pub scope: FaultScope,
    pub kind: FaultKind,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub severity: Severity,
    pub detail: Option<json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultScope {
    Node,
    Resource,
    Device,
    Claim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FaultKind {
    NodeCondition,
    ResourceUnavailable,
    DeviceTaint,
    DeviceCondition,
    BindingFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Warning {
    pub code: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Inventory {
        Inventory::new(
            vec![NodeInventory {
                name: "node-a".to_string(),
                uid: "node-uid".to_string(),
                status: "Ready".to_string(),
                schedulable: true,
                conditions: vec![NodeConditionInfo {
                    type_: "Ready".to_string(),
                    status: "True".to_string(),
                    reason: Some("KubeletReady".to_string()),
                    message: Some("ready".to_string()),
                    last_transition_time: Some("2026-12-11T09:00:00Z".to_string()),
                }],
                faults: vec![],
                resources: vec![ResourceRow {
                    name: "cpu".to_string(),
                    class: ResourceClass::Core,
                    capacity: "16".parse().unwrap(),
                    allocatable: "16".parse().unwrap(),
                    unavailable: "0".parse().unwrap(),
                    allocated: "4250m".parse().unwrap(),
                    free: "11750m".parse().unwrap(),
                    overcommitted: false,
                    faulty: false,
                    faults: vec![],
                }],
                dra_devices: vec![DraDevice {
                    driver: "gpu.example.com".to_string(),
                    pool: "pool-a".to_string(),
                    name: "gpu-0".to_string(),
                    capacity: BTreeMap::from([("memory".to_string(), "80Gi".parse().unwrap())]),
                    allocated: BTreeMap::from([("memory".to_string(), "80Gi".parse().unwrap())]),
                    free: BTreeMap::from([("memory".to_string(), "0".parse().unwrap())]),
                    faulty_capacity: BTreeMap::from([("memory".to_string(), "0".parse().unwrap())]),
                    shareable: false,
                    attributes: BTreeMap::from([("productName".to_string(), json::json!("H100"))]),
                    allocations: vec![DraAllocation {
                        claim: ObjectRef {
                            namespace: "ml".to_string(),
                            name: "train".to_string(),
                            uid: "claim-uid".to_string(),
                        },
                        request: "gpu".to_string(),
                        share_id: None,
                        consumed: BTreeMap::from([("memory".to_string(), "80Gi".parse().unwrap())]),
                        pods: vec![PodRef {
                            namespace: "ml".to_string(),
                            name: "train-0".to_string(),
                            uid: "pod-uid".to_string(),
                            node: Some("node-a".to_string()),
                        }],
                    }],
                    faults: vec![],
                    availability: None,
                }],
                pending_claims: vec![],
            }],
            ClusterWide {
                dra_devices: vec![],
                pending_claims: vec![PendingClaim {
                    namespace: "ml".to_string(),
                    name: "pending".to_string(),
                    uid: "pending-uid".to_string(),
                    node: None,
                    reserved_for: vec![],
                }],
            },
            vec![Warning {
                code: "dra-incomplete-pool".to_string(),
                message: "pool is incomplete".to_string(),
            }],
        )
    }

    #[test]
    fn json_contract_uses_camel_case_and_quantity_strings() {
        let json = json::to_value(sample()).expect("json");
        assert_eq!(json["schemaVersion"], "v1alpha1");
        assert_eq!(json["nodes"][0]["resources"][0]["free"], "11750m");
        assert_eq!(
            json["nodes"][0]["draDevices"][0]["capacity"]["memory"],
            "80Gi"
        );
        assert!(json["clusterWide"].is_object());
        assert!(json["draGroups"].is_array());
        assert!(json["warnings"].is_array());
    }

    #[test]
    fn json_and_yaml_round_trip_preserve_all_fields() {
        let inventory = sample();
        let json = json::to_string(&inventory).expect("json");
        let from_json: Inventory = json::from_str(&json).expect("json parse");
        assert_eq!(from_json, inventory);

        let yaml = serde_saphyr::to_string(&inventory).expect("yaml");
        let from_yaml: Inventory = serde_saphyr::from_str(&yaml).expect("yaml parse");
        assert_eq!(from_yaml, inventory);
    }
}
