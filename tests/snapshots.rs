use std::path::Path;

use k8s_openapi::api::core::v1::{Node, Pod};
use k8s_openapi::api::resource::v1::{ResourceClaim, ResourceSlice};
use kubectl_nodes::collect::Collected;
use kubectl_nodes::model::{ClusterWide, Inventory};
use kubectl_nodes::render::{structured, table};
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
        .analyze(&[], &kubectl_nodes::cli::GroupBy::default())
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
        &table::render(&load("classic"), &kubectl_nodes::cli::GroupBy::default()),
    );
    compare(
        "dra.table.txt",
        &table::render(&load("dra"), &kubectl_nodes::cli::GroupBy::default()),
    );
    compare(
        "dra-name.table.txt",
        &table::render(&load("dra"), &"name".parse().unwrap()),
    );
    compare(
        "faults.table.txt",
        &table::render(&load("faults"), &kubectl_nodes::cli::GroupBy::default()),
    );
    compare(
        "empty.table.txt",
        &table::render(
            &Inventory::new(vec![], ClusterWide::default(), vec![]),
            &kubectl_nodes::cli::GroupBy::default(),
        ),
    );
}

#[test]
fn structured_snapshots() {
    let dra = load("dra");
    compare("dra.json", &structured::json(&dra).expect("json snapshot"));
    compare("dra.yaml", &structured::yaml(&dra).expect("yaml snapshot"));
}
