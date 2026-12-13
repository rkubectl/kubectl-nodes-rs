use kube::api;

use super::*;

pub trait KubeReader {
    fn pods(&self) -> api::Api<corev1::Pod>;

    fn nodes(&self) -> api::Api<corev1::Node>;

    fn slices(&self) -> api::Api<resourcev1::ResourceSlice>;

    fn claims(&self) -> api::Api<resourcev1::ResourceClaim>;
}

impl KubeReader for kube::Client {
    fn pods(&self) -> api::Api<corev1::Pod> {
        api::Api::all(self.clone())
    }

    fn nodes(&self) -> api::Api<corev1::Node> {
        api::Api::all(self.clone())
    }

    fn slices(&self) -> api::Api<resourcev1::ResourceSlice> {
        api::Api::all(self.clone())
    }

    fn claims(&self) -> api::Api<resourcev1::ResourceClaim> {
        api::Api::all(self.clone())
    }
}

/// A testable read surface over the Kubernetes API.
#[expect(
    async_fn_in_trait,
    reason = "the trait is internal and only used with concrete readers"
)]
pub trait ClusterReader {
    async fn list_nodes(&self, selector: Option<&str>) -> kube::Result<Vec<corev1::Node>>;
    async fn list_pods(&self) -> kube::Result<Vec<corev1::Pod>>;
    async fn list_slices(&self) -> kube::Result<Vec<resourcev1::ResourceSlice>>;
    async fn list_claims(&self) -> kube::Result<Vec<resourcev1::ResourceClaim>>;
}

impl ClusterReader for kube::Client {
    async fn list_nodes(&self, selector: Option<&str>) -> kube::Result<Vec<corev1::Node>> {
        let params = match selector {
            Some(selector) => api::ListParams::default().labels(selector),
            None => api::ListParams::default(),
        };
        self.nodes().list(&params).await.map(|list| list.items)
    }

    async fn list_pods(&self) -> kube::Result<Vec<corev1::Pod>> {
        let params = api::ListParams::default();
        self.pods().list(&params).await.map(|list| list.items)
    }

    async fn list_slices(&self) -> kube::Result<Vec<resourcev1::ResourceSlice>> {
        let params = api::ListParams::default();
        self.slices().list(&params).await.map(|list| list.items)
    }

    async fn list_claims(&self) -> kube::Result<Vec<resourcev1::ResourceClaim>> {
        let params = api::ListParams::default();
        self.claims().list(&params).await.map(|list| list.items)
    }
}
