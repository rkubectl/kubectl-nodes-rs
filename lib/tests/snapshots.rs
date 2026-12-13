#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "integration tests assert by panicking"
)]

use std::path::Path;

use k8s_openapi::api::core::v1::{Node, Pod};
use k8s_openapi::api::resource::v1::{ResourceClaim, ResourceSlice};
use kubectl_nodes_lib::collect::Collected;
use kubectl_nodes_lib::model::{ClusterWide, Inventory};
use serde::Deserialize;
use serde_json as json;

#[derive(Debug, Deserialize)]
struct Fixture {
    nodes: Vec<Node>,
    #[serde(default)]
    pods: Vec<Pod>,
    #[serde(default)]
    slices: Vec<ResourceSlice>,
    #[serde(default)]
    claims: Vec<ResourceClaim>,
}

fn load(name: &str) -> Inventory {
    let text = std::fs::read_to_string(format!("tests/fixtures/{name}.json")).expect("fixture");
    let fixture: Fixture = json::from_str(&text).expect("parse fixture");
    let collected = Collected {
        nodes: fixture.nodes,
        pods: fixture.pods,
        slices: fixture.slices,
        claims: fixture.claims,
        warnings: Vec::new(),
    };
    collected
        .analyze(&[], &kubectl_nodes_lib::cli::GroupBy::default())
        .expect("analyze")
}

fn update() -> bool {
    std::env::var_os("UPDATE_SNAPSHOTS").is_some()
}

fn compare(name: &str, actual: &str) {
    let path = Path::new("tests/fixtures/expected").join(name);
    if update() {
        std::fs::create_dir_all(path.parent().unwrap()).expect("snapshot dir");
        std::fs::write(&path, actual).expect("write snapshot");
    }
    let expected = std::fs::read_to_string(&path).expect("read snapshot");
    assert_eq!(actual, expected, "snapshot mismatch: {}", path.display());
}

#[test]
fn table_snapshots() {
    compare(
        "classic.table.txt",
        &load("classic").render_table(&kubectl_nodes_lib::cli::GroupBy::default(), false),
    );
    compare(
        "dra.table.txt",
        &load("dra").render_table(&kubectl_nodes_lib::cli::GroupBy::default(), false),
    );
    compare(
        "dra-name.table.txt",
        &load("dra").render_table(&"name".parse().unwrap(), false),
    );
    compare(
        "faults.table.txt",
        &load("faults").render_table(&kubectl_nodes_lib::cli::GroupBy::default(), false),
    );
    compare(
        "faults-extended.table.txt",
        &load("faults").render_table(&kubectl_nodes_lib::cli::GroupBy::default(), true),
    );
    compare(
        "empty.table.txt",
        &Inventory::new(vec![], ClusterWide::default(), vec![])
            .render_table(&kubectl_nodes_lib::cli::GroupBy::default(), false),
    );
}

#[test]
fn structured_snapshots() {
    let dra = load("dra");
    compare("dra.json", &dra.to_json().expect("json snapshot"));
    compare("dra.yaml", &dra.to_yaml().expect("yaml snapshot"));
}
