//! Classic resource accounting from node status and scheduled pod requests.

use crate::error::Result;
use crate::faults;
use crate::model::{Fault, ResourceClass, ResourceRow, Warning};
use crate::quantity::{self, Quantity};
use k8s_openapi::api::core::v1::{Container, Node, Pod};
use std::collections::{BTreeMap, BTreeSet};

fn is_sidecar(container: &Container) -> bool {
    container.restart_policy.as_deref() == Some("Always")
}

fn is_terminal(pod: &Pod) -> bool {
    matches!(
        pod.status
            .as_ref()
            .and_then(|status| status.phase.as_deref()),
        Some("Succeeded" | "Failed")
    )
}

fn is_pod_level_supported(name: &str) -> bool {
    matches!(name, "cpu" | "memory") || name.starts_with("hugepages-")
}

fn container_requests(container: &Container, context: &str) -> Result<BTreeMap<String, Quantity>> {
    let Some(requests) = container
        .resources
        .as_ref()
        .and_then(|resources| resources.requests.as_ref())
    else {
        return Ok(BTreeMap::new());
    };

    requests
        .iter()
        .map(|(name, value)| {
            Ok((
                name.clone(),
                quantity::from_api(value, format!("{context}/{name}"))?,
            ))
        })
        .collect()
}

fn add_requests(
    total: &mut BTreeMap<String, Quantity>,
    requests: &BTreeMap<String, Quantity>,
    context: &str,
) -> Result<()> {
    for (name, value) in requests {
        quantity::add_to(total, name, value.clone(), context)?;
    }
    Ok(())
}

fn max_requests(total: &mut BTreeMap<String, Quantity>, requests: &BTreeMap<String, Quantity>) {
    for (name, value) in requests {
        quantity::max_into(total, name, value.clone());
    }
}

/// Effective scheduling requests for one pod, matching Kubernetes' aggregation
/// across regular containers, sidecars, init containers, pod-level requests,
/// and pod overhead.
pub fn effective_requests(pod: &Pod) -> Result<BTreeMap<String, Quantity>> {
    let Some(spec) = pod.spec.as_ref() else {
        return Ok(BTreeMap::new());
    };
    let pod_name = pod.metadata.name.as_deref().unwrap_or("<unnamed>");
    let namespace = pod.metadata.namespace.as_deref().unwrap_or("default");
    let context = format!("pod {namespace}/{pod_name}");

    let mut total = BTreeMap::new();
    for container in &spec.containers {
        let requests = container_requests(container, &format!("{context}/{}", container.name))?;
        add_requests(&mut total, &requests, &context)?;
    }

    let mut sidecars: BTreeMap<String, Quantity> = BTreeMap::new();
    let mut init_peak: BTreeMap<String, Quantity> = BTreeMap::new();
    for container in spec.init_containers.as_deref().unwrap_or_default() {
        let mut requests = container_requests(container, &format!("{context}/{}", container.name))?;
        if is_sidecar(container) {
            add_requests(&mut total, &requests, &context)?;
            add_requests(&mut sidecars, &requests, &context)?;
        } else {
            add_requests(&mut requests, &sidecars, &context)?;
            max_requests(&mut init_peak, &requests);
        }
    }
    max_requests(&mut total, &init_peak);

    if let Some(requests) = spec
        .resources
        .as_ref()
        .and_then(|resources| resources.requests.as_ref())
    {
        let mut supported = BTreeMap::new();
        for (name, value) in requests {
            if is_pod_level_supported(name) {
                supported.insert(
                    name.clone(),
                    quantity::from_api(value, format!("{context}/pod-level/{name}"))?,
                );
            }
        }
        if !supported.is_empty() {
            total.extend(supported);
        }
    }

    if let Some(overhead) = spec.overhead.as_ref() {
        let converted: BTreeMap<String, Quantity> = overhead
            .iter()
            .map(|(name, value)| {
                Ok((
                    name.clone(),
                    quantity::from_api(value, format!("{context}/overhead/{name}"))?,
                ))
            })
            .collect::<Result<_>>()?;
        add_requests(&mut total, &converted, &context)?;
    }

    Ok(total)
}

fn classify(name: &str) -> ResourceClass {
    match name {
        "cpu" | "memory" | "ephemeral-storage" | "pods" => ResourceClass::Core,
        name if name.starts_with("hugepages-") => ResourceClass::Hugepage,
        name if name.contains('/') => ResourceClass::Extended,
        _ => ResourceClass::Other,
    }
}

fn resource_rank(name: &str) -> (u8, String) {
    let rank = match name {
        "cpu" => 0,
        "memory" => 1,
        "ephemeral-storage" => 2,
        "pods" => 3,
        _ if name.starts_with("hugepages-") => 4,
        _ => 5,
    };
    (rank, name.to_string())
}

fn quantity_map(node: &Node, name: &str, context: &str) -> Result<BTreeMap<String, Quantity>> {
    let values = match name {
        "capacity" => node
            .status
            .as_ref()
            .and_then(|status| status.capacity.as_ref()),
        "allocatable" => node
            .status
            .as_ref()
            .and_then(|status| status.allocatable.as_ref()),
        _ => None,
    };
    values
        .map(|values| {
            values
                .iter()
                .map(|(name, value)| {
                    Ok((
                        name.clone(),
                        quantity::from_api(value, format!("{context}/{name}"))?,
                    ))
                })
                .collect()
        })
        .unwrap_or_else(|| Ok(BTreeMap::new()))
}

/// Build the classic resource ledger for one node.
pub fn build_resources(
    node: &Node,
    pods: &[Pod],
    warnings: &mut Vec<Warning>,
) -> Result<Vec<ResourceRow>> {
    let node_name = node.metadata.name.clone().unwrap_or_default();
    let context = format!("node {node_name}");
    let capacity = quantity_map(node, "capacity", &format!("{context} capacity"))?;
    let allocatable = quantity_map(node, "allocatable", &format!("{context} allocatable"))?;

    let included: Vec<&Pod> = pods
        .iter()
        .filter(|pod| {
            pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref()) == Some(node_name.as_str())
                && !is_terminal(pod)
        })
        .collect();

    let mut allocated: BTreeMap<String, Quantity> = BTreeMap::new();
    for pod in &included {
        let requests = effective_requests(pod)?;
        let pod_name = pod.metadata.name.as_deref().unwrap_or("<unnamed>");
        for (name, value) in requests {
            quantity::add_to(
                &mut allocated,
                &name,
                value,
                &format!("{context} allocated/{name} via pod {pod_name}"),
            )?;
        }
    }

    let mut names: BTreeSet<String> = capacity.keys().cloned().collect();
    names.extend(allocatable.keys().cloned());

    let unknown: Vec<String> = allocated
        .keys()
        .filter(|name| !names.contains(*name))
        .cloned()
        .collect();
    for name in unknown {
        warnings.push(faults::warning(
            "request-resource-not-on-node",
            format!("{context}: pods request {name}, which the node does not advertise"),
        ));
    }

    let mut rows = Vec::new();
    for name in names {
        let zero = quantity::zero();
        let capacity_value = capacity.get(&name).cloned().unwrap_or_else(|| zero.clone());
        let allocatable_value = allocatable
            .get(&name)
            .cloned()
            .or_else(|| capacity.get(&name).cloned())
            .unwrap_or_else(|| zero.clone());
        let allocated_value = if name == "pods" {
            Quantity::from(included.len() as i128)
        } else {
            allocated
                .get(&name)
                .cloned()
                .unwrap_or_else(|| zero.clone())
        };
        let unavailable = quantity::sub_clamped(
            &capacity_value,
            &allocatable_value,
            &format!("{context}/{name}"),
        )?;
        let free = quantity::sub_clamped(
            &allocatable_value,
            &allocated_value,
            &format!("{context}/{name}"),
        )?;
        let overcommitted = allocated_value > allocatable_value;
        let class = classify(&name);

        let mut row_faults: Vec<Fault> = Vec::new();
        if class == ResourceClass::Extended && unavailable > zero {
            row_faults.push(faults::resource_gap_fault(
                &name,
                &capacity_value,
                &allocatable_value,
            ));
        }
        faults::sort_faults(&mut row_faults);
        let faulty = !row_faults.is_empty();

        rows.push(ResourceRow {
            name,
            class,
            capacity: capacity_value,
            allocatable: allocatable_value,
            unavailable,
            allocated: allocated_value,
            free,
            overcommitted,
            faulty,
            faults: row_faults,
        });
    }

    rows.sort_by_key(|row| resource_rank(&row.name));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(value: serde_json::Value) -> Pod {
        serde_json::from_value(value).expect("pod")
    }

    fn node(value: serde_json::Value) -> Node {
        serde_json::from_value(value).expect("node")
    }

    fn pod_with_spec(name: &str, node_name: &str, spec: serde_json::Value) -> Pod {
        let mut value = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": name, "namespace": "default", "uid": name},
            "spec": spec,
            "status": {"phase": "Running"}
        });
        value["spec"]["nodeName"] = json!(node_name);
        pod(value)
    }

    fn container(requests: serde_json::Value) -> serde_json::Value {
        json!({"name": "c", "image": "example", "resources": {"requests": requests}})
    }

    #[test]
    fn regular_containers_sum() {
        let pod = pod_with_spec(
            "p1",
            "node-a",
            json!({"containers": [container(json!({"cpu": "100m", "memory": "128Mi"})), container(json!({"cpu": "250m", "memory": "64Mi"}))]}),
        );
        let requests = effective_requests(&pod).expect("requests");
        assert_eq!(requests["cpu"].to_string(), "350m");
        assert_eq!(requests["memory"].to_string(), "192Mi");
    }

    #[test]
    fn init_peak_and_sidecars_are_combined() {
        let pod = pod_with_spec(
            "p1",
            "node-a",
            json!({
                "containers": [container(json!({"cpu": "500m"}))],
                "initContainers": [
                    {"name": "sidecar", "image": "example", "restartPolicy": "Always", "resources": {"requests": {"cpu": "200m"}}},
                    {"name": "init", "image": "example", "resources": {"requests": {"cpu": "1"}}}
                ]
            }),
        );
        let requests = effective_requests(&pod).expect("requests");
        assert_eq!(requests["cpu"].to_string(), "1200m");
    }

    #[test]
    fn sidecar_after_init_does_not_raise_that_init_peak() {
        let pod = pod_with_spec(
            "p1",
            "node-a",
            json!({
                "containers": [container(json!({"cpu": "100m"}))],
                "initContainers": [
                    {"name": "init", "image": "example", "resources": {"requests": {"cpu": "1"}}},
                    {"name": "sidecar", "image": "example", "restartPolicy": "Always", "resources": {"requests": {"cpu": "500m"}}}
                ]
            }),
        );
        let requests = effective_requests(&pod).expect("requests");
        assert_eq!(requests["cpu"].to_string(), "1");
    }

    #[test]
    fn overhead_and_pod_level_requests_apply() {
        let pod = pod_with_spec(
            "p1",
            "node-a",
            json!({
                "containers": [container(json!({"cpu": "500m", "memory": "1Gi"}))],
                "overhead": {"cpu": "100m"},
                "resources": {"requests": {"cpu": "2", "memory": "4Gi"}}
            }),
        );
        let requests = effective_requests(&pod).expect("requests");
        assert_eq!(requests["cpu"].to_string(), "2100m");
        assert_eq!(requests["memory"].to_string(), "4Gi");
    }

    #[test]
    fn terminal_and_unbound_pods_are_excluded() {
        let node = node(json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": "node-a"},
            "status": {
                "capacity": {"cpu": "4", "memory": "8Gi", "pods": "10"},
                "allocatable": {"cpu": "4", "memory": "8Gi", "pods": "10"}
            }
        }));
        let mut running = pod_with_spec(
            "running",
            "node-a",
            json!({"containers": [container(json!({"cpu": "500m"}))]}),
        );
        running.status.as_mut().unwrap().phase = Some("Running".to_string());
        let mut done = pod_with_spec(
            "done",
            "node-a",
            json!({"containers": [container(json!({"cpu": "1"}))]}),
        );
        done.status.as_mut().unwrap().phase = Some("Succeeded".to_string());
        let unbound = pod(json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "unbound", "namespace": "default"},
            "spec": {"containers": [container(json!({"cpu": "1"}))]},
            "status": {"phase": "Pending"}
        }));

        let mut warnings = Vec::new();
        let rows = build_resources(&node, &[running, done, unbound], &mut warnings).expect("rows");
        let cpu = rows.iter().find(|row| row.name == "cpu").unwrap();
        assert_eq!(cpu.allocated.to_string(), "500m");
        assert_eq!(cpu.free.to_string(), "3500m");
        let pods = rows.iter().find(|row| row.name == "pods").unwrap();
        assert_eq!(pods.allocated.to_string(), "1");
    }

    #[test]
    fn free_is_floored_and_overcommit_is_flagged() {
        let node = node(json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": "node-a"},
            "status": {
                "capacity": {"cpu": "4"},
                "allocatable": {"cpu": "2"}
            }
        }));
        let pod = pod_with_spec(
            "p1",
            "node-a",
            json!({"containers": [container(json!({"cpu": "3"}))]}),
        );
        let rows = build_resources(&node, &[pod], &mut Vec::new()).expect("rows");
        let cpu = rows.iter().find(|row| row.name == "cpu").unwrap();
        assert_eq!(cpu.free.to_string(), "0");
        assert!(cpu.overcommitted);
        assert_eq!(cpu.unavailable.to_string(), "2");
    }

    #[test]
    fn extended_gap_is_faulty_but_core_reservation_is_not() {
        let node = node(json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": "node-a"},
            "status": {
                "capacity": {"cpu": "16", "nvidia.com/gpu": "8"},
                "allocatable": {"cpu": "15", "nvidia.com/gpu": "6"}
            }
        }));
        let rows = build_resources(&node, &[], &mut Vec::new()).expect("rows");
        let cpu = rows.iter().find(|row| row.name == "cpu").unwrap();
        assert!(!cpu.faulty);
        assert_eq!(cpu.unavailable.to_string(), "1");

        let gpu = rows
            .iter()
            .find(|row| row.name == "nvidia.com/gpu")
            .unwrap();
        assert!(gpu.faulty);
        assert_eq!(gpu.unavailable.to_string(), "2");
        assert_eq!(
            gpu.faults[0].kind,
            crate::model::FaultKind::ResourceUnavailable
        );
    }
}
