use super::*;
use std::fmt;
use std::str::FromStr;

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

    /// Comma-separated DRA grouping keys: driver, type, pool, or name.
    #[arg(
        long,
        value_name = "KEYS",
        default_value = "driver,type",
        value_parser = parse_group_by
    )]
    pub group_by: GroupBy,

    /// Skip ResourceSlice and ResourceClaim collection.
    #[arg(long)]
    pub no_dra: bool,

    /// Include classic extended resources when DRA data is present.
    #[arg(long)]
    pub include_extended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Yaml,
}

/// A DRA device attribute or identity field used for grouping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroupKey {
    Driver,
    Type,
    Pool,
    Name,
}

impl GroupKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Driver => "driver",
            Self::Type => "type",
            Self::Pool => "pool",
            Self::Name => "name",
        }
    }

    pub fn header(self) -> &'static str {
        match self {
            Self::Driver => "DRIVER",
            Self::Type => "TYPE",
            Self::Pool => "POOL",
            Self::Name => "DEVICE",
        }
    }
}

impl FromStr for GroupKey {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "driver" => Ok(Self::Driver),
            "type" => Ok(Self::Type),
            "pool" => Ok(Self::Pool),
            "name" => Ok(Self::Name),
            other => Err(format!(
                "unsupported group key {other:?}; expected driver, type, pool, or name"
            )),
        }
    }
}

/// Ordered set of grouping keys for DRA devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupBy {
    keys: Vec<GroupKey>,
}

impl GroupBy {
    pub fn keys(&self) -> &[GroupKey] {
        &self.keys
    }

    /// `name` is the detailed one-row-per-device mode.
    pub fn is_detailed(&self) -> bool {
        self.keys.as_slice() == [GroupKey::Name]
    }
}

impl Default for GroupBy {
    fn default() -> Self {
        Self {
            keys: vec![GroupKey::Driver, GroupKey::Type],
        }
    }
}

impl FromStr for GroupBy {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut keys = Vec::new();
        for part in value
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            let key = part.parse::<GroupKey>()?;
            if !keys.contains(&key) {
                keys.push(key);
            }
        }

        if keys.is_empty() {
            return Err("at least one group key is required".to_string());
        }
        if keys.contains(&GroupKey::Name) && keys.len() > 1 {
            return Err("group key \"name\" cannot be combined with other keys".to_string());
        }
        // Pool names are scoped to a driver; grouping by pool alone would
        // otherwise merge same-named pools from different drivers.
        if keys.contains(&GroupKey::Pool) && !keys.contains(&GroupKey::Driver) {
            keys.insert(0, GroupKey::Driver);
        }

        Ok(Self { keys })
    }
}

impl fmt::Display for GroupBy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.keys.iter().map(|key| key.as_str()).collect();
        formatter.write_str(&keys.join(","))
    }
}

fn parse_group_by(value: &str) -> Result<GroupBy, String> {
    value.parse()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_grouping_is_driver_and_type() {
        let group_by = GroupBy::default();
        assert_eq!(group_by.keys(), [GroupKey::Driver, GroupKey::Type]);
        assert_eq!(group_by.to_string(), "driver,type");
        assert!(!group_by.is_detailed());
    }

    #[test]
    fn name_is_the_detailed_mode() {
        let group_by: GroupBy = "name".parse().expect("name grouping");
        assert!(group_by.is_detailed());
        assert_eq!(group_by.to_string(), "name");
    }

    #[test]
    fn duplicates_are_removed_and_invalid_keys_are_rejected() {
        let group_by: GroupBy = "driver,driver,pool".parse().expect("deduplicated");
        assert_eq!(group_by.keys(), [GroupKey::Driver, GroupKey::Pool]);

        let pool: GroupBy = "pool".parse().expect("pool grouping");
        assert_eq!(pool.keys(), [GroupKey::Driver, GroupKey::Pool]);

        assert!("driver,wat".parse::<GroupBy>().is_err());
        assert!("name,driver".parse::<GroupBy>().is_err());
    }
}
