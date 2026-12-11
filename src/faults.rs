//! Node-level and resource-level fault extraction.

use crate::model::{Fault, FaultKind, FaultScope, NodeConditionInfo, Severity, Warning};
use crate::quantity::Quantity;
use k8s_openapi::api::core::v1::{Node, NodeCondition};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{Condition, Time};
use serde_json::json;

/// Format an optional Kubernetes timestamp.
pub fn format_time(time: &Option<Time>) -> Option<String> {
    time.as_ref().map(|time| time.0.to_string())
}

fn condition_info(condition: &NodeCondition) -> NodeConditionInfo {
    NodeConditionInfo {
        type_: condition.type_.clone(),
        status: condition.status.clone(),
        reason: condition.reason.clone(),
        message: condition.message.clone(),
        last_transition_time: format_time(&condition.last_transition_time),
    }
}

fn node_condition_detail(condition: &NodeCondition) -> serde_json::Value {
    json!({
        "type": condition.type_,
        "status": condition.status,
        "reason": condition.reason,
        "message": condition.message,
        "lastTransitionTime": format_time(&condition.last_transition_time),
    })
}

fn meta_condition_detail(condition: &Condition) -> serde_json::Value {
    json!({
        "type": condition.type_,
        "status": condition.status,
        "reason": condition.reason,
        "message": condition.message,
        "lastTransitionTime": condition.last_transition_time.0.to_string(),
    })
}

/// Derive node readiness, scheduling state, conditions, and node faults.
pub fn node_status_and_faults(node: &Node) -> (String, bool, Vec<NodeConditionInfo>, Vec<Fault>) {
    let conditions = node
        .status
        .as_ref()
        .and_then(|status| status.conditions.as_deref())
        .unwrap_or_default();
    let mut faults = Vec::new();
    let ready = conditions
        .iter()
        .find(|condition| condition.type_ == "Ready");

    let status = match ready {
        Some(condition) if condition.status == "True" => "Ready",
        Some(condition) if condition.status == "False" => {
            faults.push(node_fault(condition, Severity::Critical));
            "NotReady"
        }
        Some(condition) => {
            faults.push(node_fault(condition, Severity::Critical));
            "Unknown"
        }
        None => {
            faults.push(Fault {
                scope: FaultScope::Node,
                kind: FaultKind::NodeCondition,
                reason: Some("ReadyConditionMissing".to_string()),
                message: Some("node has no Ready condition".to_string()),
                severity: Severity::Warning,
                detail: Some(json!({"type": "Ready", "status": "Missing"})),
            });
            "Unknown"
        }
    };

    for condition in conditions {
        if condition.status != "True" {
            continue;
        }
        if matches!(
            condition.type_.as_str(),
            "MemoryPressure" | "DiskPressure" | "PIDPressure" | "NetworkUnavailable"
        ) {
            faults.push(node_fault(condition, Severity::Warning));
        }
    }

    sort_faults(&mut faults);
    let schedulable = !node
        .spec
        .as_ref()
        .and_then(|spec| spec.unschedulable)
        .unwrap_or(false);

    (
        status.to_string(),
        schedulable,
        conditions.iter().map(condition_info).collect(),
        faults,
    )
}

fn node_fault(condition: &NodeCondition, severity: Severity) -> Fault {
    Fault {
        scope: FaultScope::Node,
        kind: FaultKind::NodeCondition,
        reason: condition.reason.clone(),
        message: condition.message.clone(),
        severity,
        detail: Some(node_condition_detail(condition)),
    }
}

/// A non-core resource reported below its capacity is considered unavailable.
pub fn resource_gap_fault(name: &str, capacity: &Quantity, allocatable: &Quantity) -> Fault {
    Fault {
        scope: FaultScope::Resource,
        kind: FaultKind::ResourceUnavailable,
        reason: Some("allocatable below capacity".to_string()),
        message: Some(format!(
            "{name}: capacity {capacity} is above allocatable {allocatable}"
        )),
        severity: Severity::Warning,
        detail: Some(json!({
            "resource": name,
            "capacity": capacity.to_string(),
            "allocatable": allocatable.to_string(),
        })),
    }
}

/// Fault detail for a DRA device not-ready or binding-failure condition.
pub fn device_condition_fault(
    device: &str,
    claim: &str,
    condition: &Condition,
    kind: FaultKind,
) -> Fault {
    Fault {
        scope: FaultScope::Device,
        kind,
        reason: Some(condition.reason.clone()),
        message: Some(format!("{device} ({claim}): {}", condition.message)),
        severity: Severity::Warning,
        detail: Some(json!({
            "device": device,
            "claim": claim,
            "condition": meta_condition_detail(condition),
        })),
    }
}

/// Sort faults deterministically.
pub fn sort_faults(faults: &mut [Fault]) {
    faults.sort_by(|left, right| {
        (
            left.scope,
            left.kind,
            &left.reason,
            &left.message,
            &left.severity,
        )
            .cmp(&(
                right.scope,
                right.kind,
                &right.reason,
                &right.message,
                &right.severity,
            ))
    });
}

/// Build a warning used by collection and analysis.
pub fn warning(code: &str, message: impl Into<String>) -> Warning {
    Warning {
        code: code.to_string(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(value: serde_json::Value) -> Node {
        serde_json::from_value(value).expect("node")
    }

    fn base_node(conditions: serde_json::Value, unschedulable: bool) -> Node {
        node(json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": "node-a"},
            "spec": {"unschedulable": unschedulable},
            "status": {"conditions": conditions}
        }))
    }

    #[test]
    fn not_ready_node_is_critical_and_not_schedulable_when_cordoned() {
        let node = base_node(
            json!([{
                "type": "Ready",
                "status": "False",
                "reason": "KubeletNotReady",
                "message": "runtime down",
                "lastTransitionTime": "2026-12-11T09:00:00Z"
            }]),
            true,
        );

        let (status, schedulable, conditions, faults) = node_status_and_faults(&node);
        assert_eq!(status, "NotReady");
        assert!(!schedulable);
        assert_eq!(conditions.len(), 1);
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].kind, FaultKind::NodeCondition);
        assert_eq!(faults[0].reason.as_deref(), Some("KubeletNotReady"));
        assert_eq!(faults[0].severity, Severity::Critical);
    }

    #[test]
    fn pressure_and_network_conditions_are_warnings() {
        let node = base_node(
            json!([
                {"type": "Ready", "status": "True"},
                {"type": "MemoryPressure", "status": "True", "reason": "KubeletHasInsufficientMemory"},
                {"type": "DiskPressure", "status": "False"},
                {"type": "NetworkUnavailable", "status": "True", "message": "no route"}
            ]),
            false,
        );

        let (status, _, _, faults) = node_status_and_faults(&node);
        assert_eq!(status, "Ready");
        assert_eq!(faults.len(), 2);
        assert!(
            faults
                .iter()
                .all(|fault| fault.severity == Severity::Warning)
        );
    }

    #[test]
    fn missing_ready_is_unknown_warning() {
        let node = base_node(json!([]), false);
        let (status, schedulable, _, faults) = node_status_and_faults(&node);
        assert_eq!(status, "Unknown");
        assert!(schedulable);
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].severity, Severity::Warning);
        assert_eq!(faults[0].reason.as_deref(), Some("ReadyConditionMissing"));
    }

    #[test]
    fn cordon_alone_is_not_a_fault() {
        let node = base_node(json!([{"type": "Ready", "status": "True"}]), true);
        let (_, schedulable, _, faults) = node_status_and_faults(&node);
        assert!(!schedulable);
        assert!(faults.is_empty());
    }

    #[test]
    fn resource_gap_fault_carries_both_values() {
        let capacity: Quantity = "8".parse().unwrap();
        let allocatable: Quantity = "6".parse().unwrap();
        let fault = resource_gap_fault("nvidia.com/gpu", &capacity, &allocatable);
        assert_eq!(fault.kind, FaultKind::ResourceUnavailable);
        assert!(fault.message.as_deref().unwrap().contains("8"));
        assert_eq!(fault.detail.as_ref().unwrap()["allocatable"], "6");
    }
}
