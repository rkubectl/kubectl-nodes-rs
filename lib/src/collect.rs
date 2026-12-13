//! Cluster reads and node selection.

use super::*;
use k8s_openapi::Resource as _;

#[expect(
    async_fn_in_trait,
    reason = "the trait is internal and only used with concrete readers"
)]
pub trait Collector {
    async fn collect_nodes(&self, selector: Option<&str>) -> anyhow::Result<Vec<corev1::Node>>;
    async fn collect_pods(&self) -> anyhow::Result<Vec<corev1::Pod>>;
    async fn collect_slices(&self) -> anyhow::Result<Vec<resourcev1::ResourceSlice>>;
    async fn collect_claims(&self) -> anyhow::Result<Vec<resourcev1::ResourceClaim>>;
    async fn collect_with(&self, selector: Option<&str>, no_dra: bool)
    -> anyhow::Result<Collected>;
}

impl<T: ClusterReader> Collector for T {
    async fn collect_nodes(&self, selector: Option<&str>) -> anyhow::Result<Vec<corev1::Node>> {
        self.list_nodes(selector)
            .await
            .with_context(|| format!("failed to list {}", corev1::Node::URL_PATH_SEGMENT))
    }

    async fn collect_pods(&self) -> anyhow::Result<Vec<corev1::Pod>> {
        self.list_pods()
            .await
            .with_context(|| format!("failed to list {}", corev1::Pod::URL_PATH_SEGMENT))
    }

    async fn collect_slices(&self) -> anyhow::Result<Vec<resourcev1::ResourceSlice>> {
        self.list_slices().await.with_context(|| {
            format!(
                "failed to list {}",
                resourcev1::ResourceSlice::URL_PATH_SEGMENT
            )
        })
    }

    async fn collect_claims(&self) -> anyhow::Result<Vec<resourcev1::ResourceClaim>> {
        self.list_claims().await.with_context(|| {
            format!(
                "failed to list {}",
                resourcev1::ResourceClaim::URL_PATH_SEGMENT
            )
        })
    }

    /// Collect all required and optional objects for the inventory.
    ///
    /// The calls are intentionally sequential: a single CLI invocation issues
    /// only four list requests, and serializing them keeps pressure predictable
    /// on a busy API server. DRA remains both-or-none.
    async fn collect_with(
        &self,
        selector: Option<&str>,
        no_dra: bool,
    ) -> anyhow::Result<Collected> {
        let nodes = self.collect_nodes(selector).await?;
        let pods = self.collect_pods().await?;

        if no_dra {
            return Ok(Collected {
                nodes,
                pods,
                ..default()
            });
        }

        let mut warnings = Vec::new();
        let (slices, claims) = match self.collect_slices().await {
            Ok(slices) => match self.collect_claims().await {
                Ok(claims) => (slices, claims),
                Err(error) => {
                    warnings.push(dra_error_warning(&error));
                    (default(), default())
                }
            },
            Err(error) => {
                warnings.push(dra_error_warning(&error));
                (default(), default())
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
}

/// The raw objects collected in one snapshot.
#[derive(Debug, Default)]
pub struct Collected {
    pub nodes: Vec<corev1::Node>,
    pub pods: Vec<corev1::Pod>,
    pub slices: Vec<resourcev1::ResourceSlice>,
    pub claims: Vec<resourcev1::ResourceClaim>,
    pub warnings: Vec<model::Warning>,
}

impl Collected {
    /// Analyze already-collected objects into the normalized inventory.
    pub fn analyze(
        self,
        requested: &[String],
        group_by: &cli::GroupBy,
    ) -> anyhow::Result<Inventory> {
        let Self {
            nodes,
            pods,
            slices,
            claims,
            mut warnings,
        } = self;
        let nodes = select_nodes(nodes, requested)?;
        let dra = dra::analyze(&nodes, &pods, &slices, &claims, &mut warnings)?;
        let dra_groups = if group_by.is_detailed() {
            Vec::new()
        } else {
            dra::group_devices(&dra.by_node, &dra.cluster, group_by.keys())?
        };

        let mut node_inventories = Vec::new();
        for node in &nodes {
            let name = node.name_any();
            let resources = classic::build_resources(node, &pods, &mut warnings)?;
            let (status, schedulable, conditions, node_faults) =
                faults::node_status_and_faults(node);
            let dra_devices = dra.by_node.get(&name).cloned().unwrap_or_default();
            let pending_claims = dra.pending_by_node.get(&name).cloned().unwrap_or_default();
            let uid = node.uid().unwrap_or_default();

            node_inventories.push(NodeInventory {
                name,
                uid,
                status,
                schedulable,
                conditions,
                faults: node_faults,
                resources,
                dra_devices,
                pending_claims,
            });
        }

        warnings
            .sort_by(|left, right| (&left.code, &left.message).cmp(&(&right.code, &right.message)));

        Ok(Inventory::new(
            node_inventories,
            ClusterWide {
                dra_devices: dra.cluster,
                pending_claims: dra.pending_cluster,
            },
            warnings,
        )
        .with_dra_groups(dra_groups))
    }
}

/// Keep only the requested nodes while preserving deterministic ordering.
fn select_nodes(
    mut nodes: Vec<corev1::Node>,
    requested: &[String],
) -> anyhow::Result<Vec<corev1::Node>> {
    if requested.is_empty() {
        nodes.sort_by_key(|node| node.name_any());
        return Ok(nodes);
    }

    let requested: BTreeSet<&str> = requested.iter().map(String::as_str).collect();
    let available = nodes
        .iter()
        .map(|node| node.name_any())
        .collect::<BTreeSet<_>>();
    let missing = requested
        .iter()
        .filter(|name| !available.contains(**name))
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        anyhow::bail!("node(s) not found: {}", missing.join(", "));
    }

    nodes.retain(|node| requested.contains(node.name_any().as_str()));
    nodes.sort_by_key(|node| node.name_any());
    Ok(nodes)
}

fn dra_error_warning(error: &anyhow::Error) -> model::Warning {
    let (code, detail) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<kube::Error>())
        .and_then(|error| match error {
            kube::Error::Api(status) => Some((status.code, status.message.clone())),
            _ => None,
        })
        .unwrap_or_else(|| (0, error.to_string()));
    dra_warning_for_code(code, &detail)
}

/// Map an API status code to a user-facing DRA warning.
fn dra_warning_for_code(code: u16, detail: &str) -> model::Warning {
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn node(name: &str) -> corev1::Node {
        json::from_value(json::json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": name},
            "status": {"capacity": {"cpu": "1"}, "allocatable": {"cpu": "1"}}
        }))
        .expect("node")
    }

    fn slice() -> resourcev1::ResourceSlice {
        json::from_value(json::json!({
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

    fn claim() -> resourcev1::ResourceClaim {
        json::from_value(json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceClaim",
            "metadata": {"name": "claim-a", "namespace": "default", "uid": "claim-uid"},
            "spec": {"devices": {"requests": [{"name": "dev", "exactly": {"deviceClassName": "example", "count": 1}}]}}
        }))
        .expect("claim")
    }

    #[derive(Default)]
    struct RecordingReader {
        nodes: Vec<corev1::Node>,
        pods: Vec<corev1::Pod>,
        slices: Vec<resourcev1::ResourceSlice>,
        claims: Vec<resourcev1::ResourceClaim>,
        slice_calls: AtomicUsize,
        claim_calls: AtomicUsize,
        fail_pods: bool,
        fail_slices: bool,
    }

    impl ClusterReader for RecordingReader {
        async fn list_nodes(&self, _selector: Option<&str>) -> kube::Result<Vec<corev1::Node>> {
            Ok(self.nodes.clone())
        }

        async fn list_pods(&self) -> kube::Result<Vec<corev1::Pod>> {
            if self.fail_pods {
                let status: kube::core::Status = json::from_value(json::json!({
                    "status": "Failure",
                    "code": 500,
                    "message": "pods exploded"
                }))
                .expect("status");
                return Err(kube::Error::Api(Box::new(status)));
            }
            Ok(self.pods.clone())
        }

        async fn list_slices(&self) -> kube::Result<Vec<resourcev1::ResourceSlice>> {
            self.slice_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_slices {
                let status: kube::core::Status = json::from_value(json::json!({
                    "status": "Failure",
                    "code": 500,
                    "message": "slices exploded"
                }))
                .expect("status");
                return Err(kube::Error::Api(Box::new(status)));
            }
            Ok(self.slices.clone())
        }

        async fn list_claims(&self) -> kube::Result<Vec<resourcev1::ResourceClaim>> {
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
            ..default()
        };

        let collected = reader.collect_with(None, true).await.expect("collect");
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
            ..default()
        };

        let collected = reader.collect_with(None, false).await.expect("collect");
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
            ..default()
        };

        let error = reader
            .collect_with(None, true)
            .await
            .expect_err("pods should fail");
        assert!(
            format!("{error:#}").contains("failed to list pods"),
            "{error:#}"
        );
        assert!(error.chain().any(|cause| cause.is::<kube::Error>()));
    }

    #[tokio::test]
    async fn partial_dra_failure_drops_all_dra_data() {
        let reader = RecordingReader {
            nodes: vec![node("node-a")],
            slices: vec![slice()],
            claims: vec![claim()],
            fail_slices: true,
            ..default()
        };

        let collected = reader.collect_with(None, false).await.expect("collect");
        assert!(collected.slices.is_empty());
        assert!(collected.claims.is_empty());
        assert_eq!(collected.warnings.len(), 1);
        assert_eq!(collected.warnings[0].code, "dra-collection-failed");
        assert_eq!(reader.slice_calls.load(Ordering::SeqCst), 1);
        assert_eq!(reader.claim_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn node_selection_filters_and_reports_missing_names() {
        let selected =
            select_nodes(vec![node("a"), node("b")], &["b".to_string()]).expect("select");
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].name_any(), "b");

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

    #[test]
    fn dra_warning_classifies_api_status_through_context() {
        for (code, expected) in [(403, "dra-forbidden"), (404, "dra-unavailable")] {
            let status: kube::core::Status = json::from_value(json::json!({
                "status": "Failure",
                "code": code,
                "message": "request failed"
            }))
            .expect("status");
            let error = anyhow::Error::new(kube::Error::Api(Box::new(status)))
                .context("failed to list resourceslices");

            assert_eq!(dra_error_warning(&error).code, expected);
        }
    }
}
