#![doc = include_str!("../README.md")]
#![warn(clippy::use_self)]

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;

use k8s_openapi::api::core::v1 as corev1;
use k8s_openapi::api::resource::v1 as resourcev1;
use k8s_openapi::apimachinery::pkg::api::resource::Quantity as K8sQuantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1 as metav1;
use k8s_quantity::Quantity;
use kube::ResourceExt;
use serde::Deserialize;
use serde::Serialize;
use serde_json as json;
use serde_saphyr as yaml;

pub use error::Error;

use model::ClusterWide;
use model::DraDevice;
use model::Fault;
use model::Inventory;
use model::NodeInventory;
use model::ResourceClass;

use collect::Collector;
use ext::ClusterReader;

pub type Result<T, E = Error> = std::result::Result<T, E>;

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

mod ext;

/// Run the plugin using a real Kubernetes client and process stdout/stderr.
pub async fn run(args: cli::Args) -> Result<()> {
    let client = args.build_client().await.map_err(Error::Config)?;
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    args.run_with_client(client, &mut stdout, &mut stderr).await
}

fn default<T: Default>() -> T {
    T::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> corev1::Node {
        json::from_value(json::json!({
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

    fn pod(name: &str, node_name: &str) -> corev1::Pod {
        json::from_value(json::json!({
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
        let collected = collect::Collected {
            nodes: vec![node("node-a")],
            pods: vec![pod("p1", "node-a")],
            ..default()
        };
        let inventory = collected
            .analyze(&[], &cli::GroupBy::default())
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
        assert_eq!(inventory.cluster_wide, default());
    }

    #[tokio::test]
    async fn fixture_injected_run_renders_json() {
        let args = cli::Args {
            nodes: vec![],
            output: cli::OutputFormat::Json,
            selector: None,
            context: None,
            kubeconfig: None,
            group_by: cli::GroupBy::default(),
            no_dra: false,
        };
        let collected = collect::Collected {
            nodes: vec![node("node-a")],
            pods: vec![pod("p1", "node-a")],
            ..default()
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        args.run_with_collected(collected, &mut stdout, &mut stderr)
            .await
            .expect("run");
        assert!(stderr.is_empty());
        let value: json::Value = json::from_slice(&stdout).expect("json");
        assert_eq!(value["nodes"][0]["name"], "node-a");
    }

    #[test]
    fn missing_requested_node_fails() {
        let collected = collect::Collected {
            nodes: vec![node("node-a")],
            ..default()
        };
        let error = collected
            .analyze(&["node-b".to_string()], &cli::GroupBy::default())
            .expect_err("missing node");
        assert!(error.to_string().contains("node-b"));
    }
}
