use clap::Parser;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    kubectl_nodes_lib::cli::Args::parse().run().await
}
