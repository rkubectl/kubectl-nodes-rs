#![doc = include_str!("../README.md")]

pub mod classic;
pub mod cli;
pub mod client;
pub mod collect;
pub mod dra;
pub mod error;
pub mod faults;
pub mod model;
pub mod quantity;
pub mod render;

pub use error::Error;
use kube::Client;
use model::{ClusterWide, Inventory, NodeInventory};
use std::io::Write;

/// Analyze already-collected objects into the normalized inventory.
pub fn analyze(collected: collect::Collected, requested: &[String]) -> error::Result<Inventory> {
    let collect::Collected {
        nodes,
        pods,
        slices,
        claims,
        mut warnings,
    } = collected;
    let nodes = collect::select_nodes(nodes, requested)?;
    let dra = dra::analyze(&nodes, &pods, &slices, &claims, &mut warnings)?;

    let mut node_inventories = Vec::new();
    for node in &nodes {
        let name = node.metadata.name.clone().unwrap_or_default();
        let resources = classic::build_resources(node, &pods, &mut warnings)?;
        let (status, schedulable, conditions, node_faults) = faults::node_status_and_faults(node);
        let dra_devices = dra.by_node.get(&name).cloned().unwrap_or_default();
        let pending_claims = dra.pending_by_node.get(&name).cloned().unwrap_or_default();

        node_inventories.push(NodeInventory {
            name,
            uid: node.metadata.uid.clone().unwrap_or_default(),
            status,
            schedulable,
            conditions,
            faults: node_faults,
            resources,
            dra_devices,
            pending_claims,
        });
    }

    warnings.sort_by(|left, right| (&left.code, &left.message).cmp(&(&right.code, &right.message)));

    Ok(Inventory::new(
        node_inventories,
        ClusterWide {
            dra_devices: dra.cluster,
            pending_claims: dra.pending_cluster,
        },
        warnings,
    ))
}

/// Run the plugin using a real Kubernetes client and process stdout/stderr.
pub async fn run(args: cli::Args) -> error::Result<()> {
    let client = client::build_client(&args).await?;
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    run_with_client(args, client, &mut stdout, &mut stderr).await
}

/// Run the plugin with an injected client, writing to the supplied streams.
pub async fn run_with_client(
    args: cli::Args,
    client: Client,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> error::Result<()> {
    let collected = collect::collect(client, args.selector.as_deref(), args.no_dra).await?;
    run_with_collected(args, collected, stdout, stderr).await
}

/// Fixture-injectable path used by integration tests and future callers.
pub async fn run_with_collected(
    args: cli::Args,
    collected: collect::Collected,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> error::Result<()> {
    let inventory = analyze(collected, &args.nodes)?;
    render::write(&args, &inventory, stdout, stderr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClusterWide;
    use serde_json::json;

    fn node(name: &str) -> k8s_openapi::api::core::v1::Node {
        serde_json::from_value(json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": name, "uid": name},
            "status": {
                "capacity": {"cpu": "4", "memory": "8Gi", "pods": "10"},
                "allocatable": {"cpu": "4", "memory": "8Gi", "pods": "10"},
                "conditions": [{"type": "Ready", "status": "True"}]
            }
        }))
        .expect("node")
    }

    fn pod(name: &str, node_name: &str) -> k8s_openapi::api::core::v1::Pod {
        serde_json::from_value(json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": name, "namespace": "default", "uid": name},
            "spec": {
                "nodeName": node_name,
                "containers": [{
                    "name": "c",
                    "image": "example",
                    "resources": {"requests": {"cpu": "500m", "memory": "1Gi"}}
                }]
            },
            "status": {"phase": "Running"}
        }))
        .expect("pod")
    }

    #[test]
    fn analyze_assembles_nodes_resources_and_faults() {
        let inventory = analyze(
            collect::Collected {
                nodes: vec![node("node-a")],
                pods: vec![pod("p1", "node-a")],
                ..collect::Collected::default()
            },
            &[],
        )
        .expect("analyze");

        assert_eq!(inventory.nodes.len(), 1);
        assert_eq!(inventory.nodes[0].name, "node-a");
        let cpu = inventory.nodes[0]
            .resources
            .iter()
            .find(|row| row.name == "cpu")
            .expect("cpu row");
        assert_eq!(cpu.allocated.to_string(), "500m");
        assert_eq!(cpu.free.to_string(), "3500m");
        assert!(inventory.warnings.is_empty());
        assert_eq!(inventory.cluster_wide, ClusterWide::default());
    }

    #[tokio::test]
    async fn fixture_injected_run_renders_json() {
        let args = cli::Args {
            nodes: vec![],
            output: cli::OutputFormat::Json,
            selector: None,
            context: None,
            kubeconfig: None,
            no_dra: false,
        };
        let collected = collect::Collected {
            nodes: vec![node("node-a")],
            pods: vec![pod("p1", "node-a")],
            ..collect::Collected::default()
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        run_with_collected(args, collected, &mut stdout, &mut stderr)
            .await
            .expect("run");
        assert!(stderr.is_empty());
        let value: serde_json::Value = serde_json::from_slice(&stdout).expect("json");
        assert_eq!(value["nodes"][0]["name"], "node-a");
    }

    #[test]
    fn missing_requested_node_fails() {
        let error = analyze(
            collect::Collected {
                nodes: vec![node("node-a")],
                ..collect::Collected::default()
            },
            &["node-b".to_string()],
        )
        .expect_err("missing node");
        assert!(error.to_string().contains("node-b"));
    }
}
