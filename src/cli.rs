use super::*;

/// Show Kubernetes node resource inventory, including DRA devices.
#[derive(Debug, Clone, clap::Parser)]
#[command(
    name = "kubectl-nodes",
    version,
    about = "Show per-node classic and DRA resource inventory",
    long_about = None
)]
pub struct Args {
    /// Node names to report. Defaults to every node.
    #[arg(value_name = "NODE")]
    pub nodes: Vec<String>,

    /// Output format.
    #[arg(short = 'o', long, value_enum, default_value_t = OutputFormat::Table)]
    pub output: OutputFormat,

    /// Node label selector.
    #[arg(short = 'l', long, value_name = "SELECTOR")]
    pub selector: Option<String>,

    /// Kubeconfig context to use.
    #[arg(long, value_name = "CONTEXT")]
    pub context: Option<String>,

    /// Path to a kubeconfig file.
    #[arg(long, value_name = "PATH")]
    pub kubeconfig: Option<PathBuf>,

    /// Skip ResourceSlice and ResourceClaim collection.
    #[arg(long)]
    pub no_dra: bool,
}

impl Args {
    pub fn options(&self) -> kube::config::KubeConfigOptions {
        let context = self.context.clone();
        kube::config::KubeConfigOptions {
            context,
            ..default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}
