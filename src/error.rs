use thiserror::Error;

/// Errors surfaced by the plugin.
#[derive(Debug, Error)]
pub enum Error {
    #[error("failed to load Kubernetes configuration: {0}")]
    Config(String),

    #[error("failed to list {resource}: {source}")]
    List {
        resource: &'static str,
        #[source]
        source: kube::Error,
    },

    #[error("node(s) not found: {0}")]
    MissingNodes(String),

    #[error("invalid quantity {value:?} for {context}: {source}")]
    Quantity {
        context: String,
        value: String,
        #[source]
        source: k8s_quantity::QuantityParseError,
    },

    #[error("quantity arithmetic failed for {context} (alignment limit exceeded)")]
    QuantityArithmetic { context: String },

    #[error("failed to render output: {0}")]
    Render(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
