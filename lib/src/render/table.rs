//! Human-readable table output.

use tabled::Table;
use tabled::Tabled;
use tabled::settings::Style;

use super::*;

#[derive(Tabled)]
struct NodeRow {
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

trait HumanQuantity {
    fn human(&self, name: &str) -> String;
}

impl HumanQuantity for Quantity {
    fn human(&self, name: &str) -> String {
        if !matches!(name, "memory" | "ephemeral-storage") && !name.starts_with("hugepages-") {
            return self.to_string();
        }

        let raw = self.canonical_decimal();
        let Ok(mut value) = raw.parse::<f64>() else {
            return self.to_string();
        };
        if value == 0.0 {
            return "0".to_string();
        }

        const UNITS: [&str; 7] = ["B", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei"];
        let mut unit = 0;
        while value.abs() >= 1024.0 && unit + 1 < UNITS.len() {
            value /= 1024.0;
            unit += 1;
        }

        let mut text = format!("{value:.2}");
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        format!("{text}{}", UNITS[unit])
    }
}

impl QuantityMapExt for BTreeMap<String, Quantity> {
    fn display(&self) -> String {
        if self.is_empty() {
            return "-".to_string();
        }
        self.iter()
            .map(|(key, value)| format!("{key}={}", value.human(key)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl Fault {
    fn label(&self) -> String {
        self.reason
            .clone()
            .or_else(|| self.message.clone())
            .unwrap_or_else(|| "fault".to_string())
    }

    fn labels(faults: &[Self]) -> String {
        faults
            .iter()
            .map(Self::label)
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
        let reason = Fault::labels(&self.faults);
        if reason.is_empty() {
            "-".to_string()
        } else {
            reason
        }
    }
}

impl DraDevice {
    fn reason(&self) -> String {
        let reason = Fault::labels(&self.faults);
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
    pub fn render_table(&self, group_by: &cli::GroupBy, include_extended: bool) -> String {
        let cluster = if group_by.is_detailed() {
            self.render_cluster()
        } else {
            String::new()
        };
        let sections: Vec<String> = [
            self.render_nodes(group_by, include_extended),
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

    fn has_dra(&self) -> bool {
        !self.dra_groups.is_empty()
            || self.nodes.iter().any(|node| !node.dra_devices.is_empty())
            || !self.cluster_wide.dra_devices.is_empty()
    }

    fn render_nodes(&self, group_by: &cli::GroupBy, include_extended: bool) -> String {
        let show_extended = include_extended || !self.has_dra();
        let sections: Vec<String> = self
            .nodes
            .iter()
            .filter_map(|node| {
                let rows = self.node_rows(node, group_by, show_extended);
                let faults = Fault::labels(&node.faults);
                if rows.is_empty() && faults.is_empty() {
                    return None;
                }

                let mut section = format!("NODE {}  {}", node.name, node.status_label());
                if !rows.is_empty() {
                    section.push('\n');
                    section.push_str(&Table::new(rows).with(Style::blank()).to_string());
                }
                if !faults.is_empty() {
                    section.push_str("\nFAULTS  ");
                    section.push_str(&faults);
                }
                Some(section)
            })
            .collect();

        sections.join("\n\n")
    }

    fn node_rows(
        &self,
        node: &NodeInventory,
        group_by: &cli::GroupBy,
        show_extended: bool,
    ) -> Vec<NodeRow> {
        let mut rows = Vec::new();
        for resource in &node.resources {
            if !show_extended && resource.class == ResourceClass::Extended {
                continue;
            }
            rows.push(NodeRow {
                resource: resource.name.clone(),
                class: resource.class.as_str().to_string(),
                total: resource.capacity.human(&resource.name),
                allocatable: resource.allocatable.human(&resource.name),
                unavailable: resource.unavailable.human(&resource.name),
                allocated: resource.allocated.human(&resource.name),
                free: resource.free.human(&resource.name),
                faulty: if resource.faulty { "Yes" } else { "-" }.to_string(),
                reason: resource.reason(),
            });
        }
        if group_by.is_detailed() {
            for device in &node.dra_devices {
                rows.push(NodeRow {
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
        rows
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
        let text = inventory().render_table(&cli::GroupBy::default(), false);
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
        assert!(
            empty
                .render_table(&cli::GroupBy::default(), false)
                .is_empty()
        );
    }

    #[test]
    fn binary_quantities_are_humanized() {
        let memory: Quantity = "792237580Ki".parse().expect("memory");
        assert_eq!(memory.human("memory"), "755.54Gi");

        let storage: Quantity = "2163361103872".parse().expect("storage");
        assert_eq!(storage.human("ephemeral-storage"), "1.97Ti");

        let cpu: Quantity = "96105m".parse().expect("cpu");
        assert_eq!(cpu.human("cpu"), "96105m");

        let bandwidth: Quantity = "100G".parse().expect("bandwidth");
        assert_eq!(bandwidth.human("bandwidth"), "100G");
    }
}
