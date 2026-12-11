use crate::cli::Args;
use crate::error::{Error, Result};
use kube::config::{KubeConfigOptions, Kubeconfig};
use kube::{Client, Config};

fn options(args: &Args) -> KubeConfigOptions {
    KubeConfigOptions {
        context: args.context.clone(),
        ..KubeConfigOptions::default()
    }
}

/// Load a Kubernetes client configuration from explicit flags, the default
/// kubeconfig, or the in-cluster environment.
pub async fn load_config(args: &Args) -> Result<Config> {
    let config = if let Some(path) = &args.kubeconfig {
        let kubeconfig =
            Kubeconfig::read_from(path).map_err(|error| Error::Config(error.to_string()))?;
        Config::from_custom_kubeconfig(kubeconfig, &options(args))
            .await
            .map_err(|error| Error::Config(error.to_string()))?
    } else if args.context.is_some() {
        Config::from_kubeconfig(&options(args))
            .await
            .map_err(|error| Error::Config(error.to_string()))?
    } else {
        Config::infer()
            .await
            .map_err(|error| Error::Config(error.to_string()))?
    };

    Ok(config)
}

/// Build an API client for the selected context.
pub async fn build_client(args: &Args) -> Result<Client> {
    let config = load_config(args).await?;
    Client::try_from(config).map_err(|error| Error::Config(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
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
        let args = Args {
            nodes: Vec::new(),
            output: crate::cli::OutputFormat::Table,
            selector: None,
            context: Some("sample".to_string()),
            kubeconfig: Some(file.path().to_path_buf()),
            no_dra: false,
        };

        let config = load_config(&args).await.expect("load config");
        assert_eq!(config.cluster_url.to_string(), "https://127.0.0.1:6443/");
    }

    #[tokio::test]
    async fn missing_context_is_contextual() {
        let file = kubeconfig_file();
        let args = Args {
            nodes: Vec::new(),
            output: crate::cli::OutputFormat::Table,
            selector: None,
            context: Some("does-not-exist".to_string()),
            kubeconfig: Some(file.path().to_path_buf()),
            no_dra: false,
        };

        let error = load_config(&args).await.expect_err("missing context");
        assert!(error.to_string().contains("context"));
    }
}
