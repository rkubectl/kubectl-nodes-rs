//! Human-readable table output.

use tabled::Table;
use tabled::Tabled;
use tabled::settings::Style;

use super::*;

#[derive(Tabled)]
struct MainRow {
    #[tabled(rename = "NODE")]
    node: String,
    #[tabled(rename = "STATUS")]
    status: String,
    #[tabled(rename = "RESOURCE")]
    resource: String,
    #[tabled(rename = "CLASS")]
    class: String,
    #[tabled(rename = "TOTAL")]
    total: String,
    #[tabled(rename = "ALLOCATABLE")]
    allocatable: String,
    #[tabled(rename = "UNAVAILABLE")]
    unavailable: String,
    #[tabled(rename = "ALLOCATED")]
    allocated: String,
    #[tabled(rename = "FREE")]
    free: String,
    #[tabled(rename = "FAULTY")]
    faulty: String,
    #[tabled(rename = "REASON")]
    reason: String,
}

#[derive(Tabled)]
struct NodeFaultRow {
    #[tabled(rename = "NODE")]
    node: String,
    #[tabled(rename = "REASON")]
    reason: String,
}

#[derive(Tabled)]
struct ClusterRow {
    #[tabled(rename = "DRIVER")]
    driver: String,
    #[tabled(rename = "POOL")]
    pool: String,
    #[tabled(rename = "DEVICE")]
    device: String,
    #[tabled(rename = "TOTAL")]
    total: String,
    #[tabled(rename = "ALLOCATED")]
    allocated: String,
    #[tabled(rename = "FREE")]
    free: String,
    #[tabled(rename = "FAULTY")]
    faulty: String,
    #[tabled(rename = "REASON")]
    reason: String,
}

#[derive(Tabled)]
struct PendingRow {
    #[tabled(rename = "SCOPE")]
    scope: String,
    #[tabled(rename = "NAMESPACE")]
    namespace: String,
    #[tabled(rename = "CLAIM")]
    claim: String,
    #[tabled(rename = "NODE")]
    node: String,
    #[tabled(rename = "RESERVED FOR")]
    reserved_for: String,
}

fn status(node: &NodeInventory) -> String {
    if node.schedulable {
        node.status.clone()
    } else {
        format!("{} (cordoned)", node.status)
    }
}

fn fault_summary(faults: &[Fault]) -> String {
    if faults.is_empty() {
        return String::new();
    }
    faults
        .iter()
        .map(|fault| match (&fault.reason, &fault.message) {
            (Some(reason), Some(message)) => format!("{reason}: {message}"),
            (Some(reason), None) => reason.clone(),
            (None, Some(message)) => message.clone(),
            (None, None) => "fault".to_string(),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn quantity_map(map: &BTreeMap<String, Quantity>) -> String {
    if map.is_empty() {
        return "-".to_string();
    }
    map.iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn device_reason(device: &DraDevice) -> String {
    fault_summary(&device.faults)
}

fn render_main(inventory: &Inventory, group_by: &cli::GroupBy) -> String {
    let mut rows = Vec::new();
    for node in &inventory.nodes {
        for resource in &node.resources {
            let mut reason = fault_summary(&resource.faults);
            if resource.overcommitted {
                if !reason.is_empty() {
                    reason.push_str("; ");
                }
                reason.push_str("allocated exceeds allocatable");
            }
            rows.push(MainRow {
                node: node.name.clone(),
                status: status(node),
                resource: resource.name.clone(),
                class: resource.class.as_str().to_string(),
                total: resource.capacity.to_string(),
                allocatable: resource.allocatable.to_string(),
                unavailable: resource.unavailable.to_string(),
                allocated: resource.allocated.to_string(),
                free: resource.free.to_string(),
                faulty: if resource.faulty { "Yes" } else { "-" }.to_string(),
                reason: if reason.is_empty() {
                    "-".to_string()
                } else {
                    reason
                },
            });
        }
        if group_by.is_detailed() {
            for device in &node.dra_devices {
                rows.push(MainRow {
                    node: node.name.clone(),
                    status: status(node),
                    resource: format!("{}/{}/{}", device.driver, device.pool, device.name),
                    class: "dra".to_string(),
                    total: quantity_map(&device.capacity),
                    allocatable: "-".to_string(),
                    unavailable: "-".to_string(),
                    allocated: quantity_map(&device.allocated),
                    free: quantity_map(&device.free),
                    faulty: if device.faults.is_empty() { "-" } else { "Yes" }.to_string(),
                    reason: {
                        let reason = device_reason(device);
                        if reason.is_empty() {
                            "-".to_string()
                        } else {
                            reason
                        }
                    },
                });
            }
        }
    }

    if rows.is_empty() {
        return String::new();
    }
    Table::new(rows).with(Style::blank()).to_string()
}

fn render_node_faults(inventory: &Inventory) -> String {
    let mut rows = Vec::new();
    for node in &inventory.nodes {
        for fault in &node.faults {
            rows.push(NodeFaultRow {
                node: node.name.clone(),
                reason: fault_summary(std::slice::from_ref(fault)),
            });
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    format!("NODE FAULTS\n{}", Table::new(rows).with(Style::blank()))
}

fn scope_label(scope: &str) -> String {
    match scope {
        "node" => "node-local".to_string(),
        "cluster" => "cluster-wide".to_string(),
        other => other.to_string(),
    }
}

fn text_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|header| header.len()).collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.len());
        }
    }

    let mut output = String::new();
    let header_cells: Vec<String> = headers.iter().map(|header| (*header).to_string()).collect();
    append_row(&mut output, &header_cells, &widths);
    for row in rows {
        append_row(&mut output, row, &widths);
    }
    output
}

fn append_row(output: &mut String, cells: &[String], widths: &[usize]) {
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            output.push_str("  ");
        }
        output.push_str(&format!("{cell:<width$}", width = widths[index]));
    }
    while output.ends_with(' ') {
        output.pop();
    }
    output.push('\n');
}

fn render_dra_summary(inventory: &Inventory, group_by: &cli::GroupBy) -> String {
    if group_by.is_detailed() || inventory.dra_groups.is_empty() {
        return String::new();
    }

    let keys = group_by.keys();
    let mut headers: Vec<&str> = vec!["SCOPE"];
    headers.extend(keys.iter().map(|key| key.header()));
    headers.extend(["DEVICES", "ALLOCATED", "FREE", "FAULTY", "CAPACITY"]);

    let rows: Vec<Vec<String>> = inventory
        .dra_groups
        .iter()
        .map(|group| {
            let mut row = vec![scope_label(&group.scope)];
            row.extend(keys.iter().map(|key| {
                group
                    .group
                    .get(key.as_str())
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string())
            }));
            row.push(group.devices.to_string());
            row.push(group.allocated.to_string());
            row.push(group.free.to_string());
            row.push(group.faulty.to_string());
            row.push(quantity_map(&group.capacity));
            row
        })
        .collect();

    format!(
        "DRA SUMMARY (grouped by {group_by})\n{}",
        text_table(&headers, &rows)
    )
}

fn render_cluster(inventory: &Inventory) -> String {
    let mut rows = Vec::new();
    for device in &inventory.cluster_wide.dra_devices {
        rows.push(ClusterRow {
            driver: device.driver.clone(),
            pool: device.pool.clone(),
            device: device.name.clone(),
            total: quantity_map(&device.capacity),
            allocated: quantity_map(&device.allocated),
            free: quantity_map(&device.free),
            faulty: if device.faults.is_empty() { "-" } else { "Yes" }.to_string(),
            reason: {
                let reason = device_reason(device);
                if reason.is_empty() {
                    "-".to_string()
                } else {
                    reason
                }
            },
        });
    }
    if rows.is_empty() {
        return String::new();
    }
    format!(
        "CLUSTER-WIDE DRA\n{}",
        Table::new(rows).with(Style::blank())
    )
}

fn render_pending(inventory: &Inventory) -> String {
    let mut rows = Vec::new();
    for node in &inventory.nodes {
        for claim in &node.pending_claims {
            rows.push(PendingRow {
                scope: "node".to_string(),
                namespace: claim.namespace.clone(),
                claim: claim.name.clone(),
                node: node.name.clone(),
                reserved_for: claim
                    .reserved_for
                    .iter()
                    .map(|pod| format!("{}/{}", pod.namespace, pod.name))
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
    }
    for claim in &inventory.cluster_wide.pending_claims {
        rows.push(PendingRow {
            scope: "cluster".to_string(),
            namespace: claim.namespace.clone(),
            claim: claim.name.clone(),
            node: "-".to_string(),
            reserved_for: claim
                .reserved_for
                .iter()
                .map(|pod| format!("{}/{}", pod.namespace, pod.name))
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    if rows.is_empty() {
        return String::new();
    }
    format!(
        "PENDING DRA CLAIMS\n{}",
        Table::new(rows).with(Style::blank())
    )
}

/// Render the complete human-readable report.
pub fn render(inventory: &Inventory, group_by: &cli::GroupBy) -> String {
    let cluster = if group_by.is_detailed() {
        render_cluster(inventory)
    } else {
        String::new()
    };
    let sections: Vec<String> = [
        render_main(inventory, group_by),
        render_node_faults(inventory),
        render_dra_summary(inventory, group_by),
        cluster,
        render_pending(inventory),
    ]
    .into_iter()
    .filter(|section| !section.is_empty())
    .map(|section| section.trim_end().to_string())
    .collect();

    if sections.is_empty() {
        return String::new();
    }
    format!("{}\n", sections.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inventory() -> Inventory {
        Inventory::new(
            vec![NodeInventory {
                name: "node-a".to_string(),
                uid: "uid".to_string(),
                status: "NotReady".to_string(),
                schedulable: true,
                conditions: vec![model::NodeConditionInfo {
                    type_: "Ready".to_string(),
                    status: "False".to_string(),
                    reason: None,
                    message: None,
                    last_transition_time: None,
                }],
                faults: vec![Fault {
                    scope: model::FaultScope::Node,
                    kind: model::FaultKind::NodeCondition,
                    reason: Some("KubeletNotReady".to_string()),
                    message: Some("runtime down".to_string()),
                    severity: model::Severity::Critical,
                    detail: None,
                }],
                resources: vec![model::ResourceRow {
                    name: "cpu".to_string(),
                    class: ResourceClass::Core,
                    capacity: "4".parse().unwrap(),
                    allocatable: "4".parse().unwrap(),
                    unavailable: "0".parse().unwrap(),
                    allocated: "1".parse().unwrap(),
                    free: "3".parse().unwrap(),
                    overcommitted: false,
                    faulty: false,
                    faults: vec![],
                }],
                dra_devices: vec![],
                pending_claims: vec![],
            }],
            default(),
            vec![model::Warning {
                code: "dra-unavailable".to_string(),
                message: "missing".to_string(),
            }],
        )
    }

    #[test]
    fn table_has_columns_and_node_fault_once() {
        let text = render(&inventory(), &cli::GroupBy::default());
        assert!(text.contains("NODE"));
        assert!(text.contains("ALLOCATABLE"));
        assert!(text.contains("node-a"));
        assert!(text.contains("NotReady"));
        assert_eq!(text.matches("KubeletNotReady").count(), 1);
        assert!(!text.contains("\u{1b}"));
    }

    #[test]
    fn empty_inventory_renders_nothing() {
        let empty = Inventory::new(vec![], default(), vec![]);
        assert!(render(&empty, &cli::GroupBy::default()).is_empty());
    }
}
