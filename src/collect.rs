//! Cluster reads and node selection.

use crate::error::{Error, Result};
use crate::faults;
use crate::model::Warning;
use k8s_openapi::api::core::v1::{Node, Pod};
use k8s_openapi::api::resource::v1::{ResourceClaim, ResourceSlice};
use kube::Client;
use kube::api::{Api, ListParams};
use std::collections::BTreeSet;

/// The raw objects collected in one snapshot.
#[derive(Debug, Default)]
pub struct Collected {
    pub nodes: Vec<Node>,
    pub pods: Vec<Pod>,
    pub slices: Vec<ResourceSlice>,
    pub claims: Vec<ResourceClaim>,
    pub warnings: Vec<Warning>,
}

/// A testable read surface over the Kubernetes API.
#[allow(async_fn_in_trait)]
pub trait ClusterReader {
    async fn list_nodes(
        &self,
        selector: Option<&str>,
    ) -> std::result::Result<Vec<Node>, kube::Error>;
    async fn list_pods(&self) -> std::result::Result<Vec<Pod>, kube::Error>;
    async fn list_slices(&self) -> std::result::Result<Vec<ResourceSlice>, kube::Error>;
    async fn list_claims(&self) -> std::result::Result<Vec<ResourceClaim>, kube::Error>;
}

/// Production reader backed by kube-rs.
pub struct KubeReader {
    client: Client,
}

impl KubeReader {
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}

impl ClusterReader for KubeReader {
    async fn list_nodes(
        &self,
        selector: Option<&str>,
    ) -> std::result::Result<Vec<Node>, kube::Error> {
        let params = match selector {
            Some(selector) => ListParams::default().labels(selector),
            None => ListParams::default(),
        };
        Ok(Api::<Node>::all(self.client.clone())
            .list(&params)
            .await?
            .items)
    }

    async fn list_pods(&self) -> std::result::Result<Vec<Pod>, kube::Error> {
        Ok(Api::<Pod>::all(self.client.clone())
            .list(&ListParams::default())
            .await?
            .items)
    }

    async fn list_slices(&self) -> std::result::Result<Vec<ResourceSlice>, kube::Error> {
        Ok(Api::<ResourceSlice>::all(self.client.clone())
            .list(&ListParams::default())
            .await?
            .items)
    }

    async fn list_claims(&self) -> std::result::Result<Vec<ResourceClaim>, kube::Error> {
        Ok(Api::<ResourceClaim>::all(self.client.clone())
            .list(&ListParams::default())
            .await?
            .items)
    }
}

/// Collect all required and optional objects for the inventory.
pub async fn collect_with<R: ClusterReader>(
    reader: &R,
    selector: Option<&str>,
    no_dra: bool,
) -> Result<Collected> {
    if no_dra {
        let (nodes, pods) = tokio::try_join!(
            async {
                reader
                    .list_nodes(selector)
                    .await
                    .map_err(|source| Error::List {
                        resource: "nodes",
                        source,
                    })
            },
            async {
                reader.list_pods().await.map_err(|source| Error::List {
                    resource: "pods",
                    source,
                })
            }
        )?;

        return Ok(Collected {
            nodes,
            pods,
            ..Collected::default()
        });
    }

    let (nodes, pods, slices, claims) = tokio::join!(
        async {
            reader
                .list_nodes(selector)
                .await
                .map_err(|source| Error::List {
                    resource: "nodes",
                    source,
                })
        },
        async {
            reader.list_pods().await.map_err(|source| Error::List {
                resource: "pods",
                source,
            })
        },
        async {
            reader.list_slices().await.map_err(|source| Error::List {
                resource: "resourceslices",
                source,
            })
        },
        async {
            reader.list_claims().await.map_err(|source| Error::List {
                resource: "resourceclaims",
                source,
            })
        }
    );

    let nodes = nodes?;
    let pods = pods?;

    let mut warnings = Vec::new();
    let (slices, claims) = match (slices, claims) {
        (Ok(slices), Ok(claims)) => (slices, claims),
        (Err(error), _) | (_, Err(error)) => {
            warnings.push(dra_error_warning(&error));
            (Vec::new(), Vec::new())
        }
    };

    Ok(Collected {
        nodes,
        pods,
        slices,
        claims,
        warnings,
    })
}

/// Collect from a real client.
pub async fn collect(client: Client, selector: Option<&str>, no_dra: bool) -> Result<Collected> {
    collect_with(&KubeReader::new(client), selector, no_dra).await
}

/// Keep only the requested nodes while preserving deterministic ordering.
pub fn select_nodes(mut nodes: Vec<Node>, requested: &[String]) -> Result<Vec<Node>> {
    if requested.is_empty() {
        nodes.sort_by_key(|node| node.metadata.name.clone().unwrap_or_default());
        return Ok(nodes);
    }

    let requested: BTreeSet<&str> = requested.iter().map(String::as_str).collect();
    let available: BTreeSet<String> = nodes
        .iter()
        .filter_map(|node| node.metadata.name.clone())
        .collect();
    let missing: Vec<String> = requested
        .iter()
        .filter(|name| !available.contains(**name))
        .map(|name| (*name).to_string())
        .collect();
    if !missing.is_empty() {
        return Err(Error::MissingNodes(missing.join(", ")));
    }

    nodes.retain(|node| {
        node.metadata
            .name
            .as_deref()
            .is_some_and(|name| requested.contains(name))
    });
    nodes.sort_by_key(|node| node.metadata.name.clone().unwrap_or_default());
    Ok(nodes)
}

fn dra_error_warning(error: &Error) -> Warning {
    let (code, detail) = match error {
        Error::List { source, .. } => match source {
            kube::Error::Api(status) => (status.code, status.message.clone()),
            other => (0, other.to_string()),
        },
        other => (0, other.to_string()),
    };
    dra_warning_for_code(code, &detail)
}

/// Map an API status code to a user-facing DRA warning.
pub fn dra_warning_for_code(code: u16, detail: &str) -> Warning {
    match code {
        404 => faults::warning(
            "dra-unavailable",
            "the cluster does not serve resource.k8s.io/v1; DRA requires Kubernetes 1.34+ (supported baseline 1.36+)",
        ),
        403 => faults::warning(
            "dra-forbidden",
            "not authorized to list resourceslices/resourceclaims; grant list on both resources to include DRA data",
        ),
        _ => faults::warning(
            "dra-collection-failed",
            format!("failed to read DRA data: {detail}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn node(name: &str) -> Node {
        serde_json::from_value(json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": name},
            "status": {"capacity": {"cpu": "1"}, "allocatable": {"cpu": "1"}}
        }))
        .expect("node")
    }

    fn slice() -> ResourceSlice {
        serde_json::from_value(json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceSlice",
            "metadata": {"name": "slice-a"},
            "spec": {
                "driver": "example.com",
                "pool": {"name": "pool", "generation": 1, "resourceSliceCount": 1},
                "nodeName": "node-a",
                "devices": [{"name": "dev-0", "capacity": {"count": {"value": "1"}}}]
            }
        }))
        .expect("slice")
    }

    fn claim() -> ResourceClaim {
        serde_json::from_value(json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceClaim",
            "metadata": {"name": "claim-a", "namespace": "default", "uid": "claim-uid"},
            "spec": {"devices": {"requests": [{"name": "dev", "exactly": {"deviceClassName": "example", "count": 1}}]}}
        }))
        .expect("claim")
    }

    #[derive(Default)]
    struct RecordingReader {
        nodes: Vec<Node>,
        pods: Vec<Pod>,
        slices: Vec<ResourceSlice>,
        claims: Vec<ResourceClaim>,
        slice_calls: AtomicUsize,
        claim_calls: AtomicUsize,
        fail_pods: bool,
    }

    impl ClusterReader for RecordingReader {
        async fn list_nodes(
            &self,
            _selector: Option<&str>,
        ) -> std::result::Result<Vec<Node>, kube::Error> {
            Ok(self.nodes.clone())
        }

        async fn list_pods(&self) -> std::result::Result<Vec<Pod>, kube::Error> {
            if self.fail_pods {
                let status: kube::core::Status = serde_json::from_value(json!({
                    "status": "Failure",
                    "code": 500,
                    "message": "pods exploded"
                }))
                .expect("status");
                return Err(kube::Error::Api(Box::new(status)));
            }
            Ok(self.pods.clone())
        }

        async fn list_slices(&self) -> std::result::Result<Vec<ResourceSlice>, kube::Error> {
            self.slice_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.slices.clone())
        }

        async fn list_claims(&self) -> std::result::Result<Vec<ResourceClaim>, kube::Error> {
            self.claim_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.claims.clone())
        }
    }

    #[tokio::test]
    async fn no_dra_skips_dra_calls_and_warnings() {
        let reader = RecordingReader {
            nodes: vec![node("node-a")],
            slices: vec![slice()],
            claims: vec![claim()],
            ..RecordingReader::default()
        };

        let collected = collect_with(&reader, None, true).await.expect("collect");
        assert_eq!(collected.nodes.len(), 1);
        assert!(collected.slices.is_empty());
        assert!(collected.claims.is_empty());
        assert!(collected.warnings.is_empty());
        assert_eq!(reader.slice_calls.load(Ordering::SeqCst), 0);
        assert_eq!(reader.claim_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn dra_calls_run_when_enabled() {
        let reader = RecordingReader {
            nodes: vec![node("node-a")],
            slices: vec![slice()],
            claims: vec![claim()],
            ..RecordingReader::default()
        };

        let collected = collect_with(&reader, None, false).await.expect("collect");
        assert_eq!(collected.slices.len(), 1);
        assert_eq!(collected.claims.len(), 1);
        assert_eq!(reader.slice_calls.load(Ordering::SeqCst), 1);
        assert_eq!(reader.claim_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn required_list_failure_is_fatal() {
        let reader = RecordingReader {
            nodes: vec![node("node-a")],
            fail_pods: true,
            ..RecordingReader::default()
        };

        let error = collect_with(&reader, None, true)
            .await
            .expect_err("pods should fail");
        assert!(matches!(
            error,
            Error::List {
                resource: "pods",
                ..
            }
        ));
    }

    #[test]
    fn node_selection_filters_and_reports_missing_names() {
        let selected =
            select_nodes(vec![node("a"), node("b")], &["b".to_string()]).expect("select");
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].metadata.name.as_deref(), Some("b"));

        let error =
            select_nodes(vec![node("a")], &["missing".to_string()]).expect_err("missing node");
        assert!(error.to_string().contains("missing"));
    }

    #[test]
    fn dra_warning_codes_are_specific() {
        assert_eq!(dra_warning_for_code(404, "").code, "dra-unavailable");
        assert_eq!(dra_warning_for_code(403, "").code, "dra-forbidden");
        assert_eq!(
            dra_warning_for_code(500, "boom").code,
            "dra-collection-failed"
        );
    }
}
