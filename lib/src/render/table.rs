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

trait QuantityMapExt {
    fn display(&self) -> String;
}

impl QuantityMapExt for BTreeMap<String, Quantity> {
    fn display(&self) -> String {
        if self.is_empty() {
            return "-".to_string();
        }
        self.iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl Fault {
    fn summary(&self) -> String {
        match (&self.reason, &self.message) {
            (Some(reason), Some(message)) => format!("{reason}: {message}"),
            (Some(reason), None) => reason.clone(),
            (None, Some(message)) => message.clone(),
            (None, None) => "fault".to_string(),
        }
    }

    fn summarize(faults: &[Self]) -> String {
        faults
            .iter()
            .map(Self::summary)
            .collect::<Vec<_>>()
            .join("; ")
    }
}

impl NodeInventory {
    fn status_label(&self) -> String {
        if self.schedulable {
            self.status.clone()
        } else {
            format!("{} (cordoned)", self.status)
        }
    }
}

impl model::ResourceRow {
    fn reason(&self) -> String {
        let mut reason = Fault::summarize(&self.faults);
        if self.overcommitted {
            if !reason.is_empty() {
                reason.push_str("; ");
            }
            reason.push_str("allocated exceeds allocatable");
        }
        if reason.is_empty() {
            "-".to_string()
        } else {
            reason
        }
    }
}

impl DraDevice {
    fn reason(&self) -> String {
        let reason = Fault::summarize(&self.faults);
        if reason.is_empty() {
            "-".to_string()
        } else {
            reason
        }
    }
}

impl model::DraGroup {
    fn scope_label(&self) -> &'static str {
        match self.scope.as_str() {
            "node" => "node-local",
            "cluster" => "cluster-wide",
            _ => "unknown",
        }
    }
}

struct TextTable {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl TextTable {
    fn new(headers: &[&str]) -> Self {
        Self {
            headers: headers.iter().map(|header| (*header).to_string()).collect(),
            rows: Vec::new(),
        }
    }

    fn push(&mut self, row: Vec<String>) {
        debug_assert_eq!(row.len(), self.headers.len());
        self.rows.push(row);
    }

    fn render(&self) -> String {
        let mut widths: Vec<usize> = self.headers.iter().map(String::len).collect();
        for row in &self.rows {
            for (index, cell) in row.iter().enumerate() {
                widths[index] = widths[index].max(cell.len());
            }
        }

        let mut output = String::new();
        Self::append_row(&mut output, &self.headers, &widths);
        for row in &self.rows {
            Self::append_row(&mut output, row, &widths);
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
}

impl Inventory {
    /// Render the complete human-readable report.
    pub fn render_table(&self, group_by: &cli::GroupBy) -> String {
        let cluster = if group_by.is_detailed() {
            self.render_cluster()
        } else {
            String::new()
        };
        let sections: Vec<String> = [
            self.render_main(group_by),
            self.render_node_faults(),
            self.render_dra_summary(group_by),
            cluster,
            self.render_pending(),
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

    fn render_main(&self, group_by: &cli::GroupBy) -> String {
        let mut rows = Vec::new();
        for node in &self.nodes {
            for resource in &node.resources {
                rows.push(MainRow {
                    node: node.name.clone(),
                    status: node.status_label(),
                    resource: resource.name.clone(),
                    class: resource.class.as_str().to_string(),
                    total: resource.capacity.to_string(),
                    allocatable: resource.allocatable.to_string(),
                    unavailable: resource.unavailable.to_string(),
                    allocated: resource.allocated.to_string(),
                    free: resource.free.to_string(),
                    faulty: if resource.faulty { "Yes" } else { "-" }.to_string(),
                    reason: resource.reason(),
                });
            }
            if group_by.is_detailed() {
                for device in &node.dra_devices {
                    rows.push(MainRow {
                        node: node.name.clone(),
                        status: node.status_label(),
                        resource: format!("{}/{}/{}", device.driver, device.pool, device.name),
                        class: "dra".to_string(),
                        total: device.capacity.display(),
                        allocatable: "-".to_string(),
                        unavailable: "-".to_string(),
                        allocated: device.allocated.display(),
                        free: device.free.display(),
                        faulty: if device.faults.is_empty() { "-" } else { "Yes" }.to_string(),
                        reason: device.reason(),
                    });
                }
            }
        }

        if rows.is_empty() {
            return String::new();
        }
        Table::new(rows).with(Style::blank()).to_string()
    }

    fn render_node_faults(&self) -> String {
        let mut rows = Vec::new();
        for node in &self.nodes {
            for fault in &node.faults {
                rows.push(NodeFaultRow {
                    node: node.name.clone(),
                    reason: fault.summary(),
                });
            }
        }
        if rows.is_empty() {
            return String::new();
        }
        format!("NODE FAULTS\n{}", Table::new(rows).with(Style::blank()))
    }

    fn render_dra_summary(&self, group_by: &cli::GroupBy) -> String {
        if group_by.is_detailed() || self.dra_groups.is_empty() {
            return String::new();
        }

        let keys = group_by.keys();
        let mut headers: Vec<&str> = vec!["SCOPE"];
        headers.extend(keys.iter().map(|key| key.header()));
        headers.extend(["DEVICES", "ALLOCATED", "FREE", "FAULTY", "CAPACITY"]);

        let mut table = TextTable::new(&headers);
        for group in &self.dra_groups {
            let mut row = vec![group.scope_label().to_string()];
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
            row.push(group.capacity.display());
            table.push(row);
        }

        format!("DRA SUMMARY (grouped by {group_by})\n{}", table.render())
    }

    fn render_cluster(&self) -> String {
        let mut rows = Vec::new();
        for device in &self.cluster_wide.dra_devices {
            rows.push(ClusterRow {
                driver: device.driver.clone(),
                pool: device.pool.clone(),
                device: device.name.clone(),
                total: device.capacity.display(),
                allocated: device.allocated.display(),
                free: device.free.display(),
                faulty: if device.faults.is_empty() { "-" } else { "Yes" }.to_string(),
                reason: device.reason(),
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

    fn render_pending(&self) -> String {
        let mut rows = Vec::new();
        for node in &self.nodes {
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
        for claim in &self.cluster_wide.pending_claims {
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
        let text = inventory().render_table(&cli::GroupBy::default());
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
        assert!(empty.render_table(&cli::GroupBy::default()).is_empty());
    }
}
