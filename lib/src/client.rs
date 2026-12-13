use super::*;

impl cli::Args {
    fn options(&self) -> kube::config::KubeConfigOptions {
        let context = self.context.clone();
        kube::config::KubeConfigOptions {
            context,
            ..default()
        }
    }

    /// Load a Kubernetes client configuration from explicit flags, the default
    /// kubeconfig, or the in-cluster environment.
    async fn load_config(&self) -> kube::Result<kube::Config> {
        let options = self.options();
        let config = if let Some(path) = &self.kubeconfig {
            let kubeconfig = kube::config::Kubeconfig::read_from(path)?;
            kube::Config::from_custom_kubeconfig(kubeconfig, &options).await?
        } else if self.context.is_some() {
            kube::Config::from_kubeconfig(&options).await?
        } else {
            kube::Config::infer()
                .await
                .map_err(kube::Error::InferConfig)?
        };
        Ok(config)
    }

    /// Build an API client for the selected context.
    pub async fn build_client(&self) -> anyhow::Result<kube::Client> {
        let config = self
            .load_config()
            .await
            .context("failed to load Kubernetes configuration")?;
        kube::Client::try_from(config).context("failed to build Kubernetes client")
    }

    /// Fixture-injectable path used by integration tests and future callers.
    pub fn run_with_collected(
        self,
        collected: collect::Collected,
        stdout: &mut dyn io::Write,
        stderr: &mut dyn io::Write,
    ) -> anyhow::Result<()> {
        let inventory = collected.analyze(&self.nodes, &self.group_by)?;
        self.write(&inventory, stdout, stderr)
    }

    /// Run the plugin with an injected client, writing to the supplied streams.
    async fn run_with_client(
        self,
        client: kube::Client,
        stdout: &mut dyn io::Write,
        stderr: &mut dyn io::Write,
    ) -> anyhow::Result<()> {
        let collected = client
            .collect_with(self.selector.as_deref(), self.no_dra)
            .await?;
        self.run_with_collected(collected, stdout, stderr)
    }

    /// Run the plugin using a real Kubernetes client and process stdout/stderr.
    pub async fn run(self) -> anyhow::Result<()> {
        let client = self.build_client().await?;
        let mut stdout = io::stdout();
        let mut stderr = io::stderr();
        self.run_with_client(client, &mut stdout, &mut stderr).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use io::Write;
    use tempfile::NamedTempFile;

    fn kubeconfig_file() -> NamedTempFile {
        let mut file = NamedTempFile::new().expect("temp kubeconfig");
        write!(
            file,
            r#"apiVersion: v1
kind: Config
clusters:
- name: sample
  cluster:
    server: https://127.0.0.1:6443
contexts:
- name: sample
  context:
    cluster: sample
    user: sample
current-context: sample
users:
- name: sample
  user:
    token: test-token
"#
        )
        .expect("write kubeconfig");
        file
    }

    #[tokio::test]
    async fn loads_an_explicit_kubeconfig() {
        let file = kubeconfig_file();
        let args = cli::Args {
            nodes: Vec::new(),
            output: cli::OutputFormat::Table,
            selector: None,
            context: Some("sample".to_string()),
            kubeconfig: Some(file.path().to_path_buf()),
            group_by: cli::GroupBy::default(),
            no_dra: false,
            include_extended: false,
        };

        let config = args.load_config().await.expect("load config");
        assert_eq!(config.cluster_url.to_string(), "https://127.0.0.1:6443/");
    }

    #[tokio::test]
    async fn missing_context_is_contextual() {
        let file = kubeconfig_file();
        let args = cli::Args {
            nodes: Vec::new(),
            output: cli::OutputFormat::Table,
            selector: None,
            context: Some("does-not-exist".to_string()),
            kubeconfig: Some(file.path().to_path_buf()),
            group_by: cli::GroupBy::default(),
            no_dra: false,
            include_extended: false,
        };

        let error = args.load_config().await.expect_err("missing context");
        assert!(error.to_string().contains("context"));
    }
}
