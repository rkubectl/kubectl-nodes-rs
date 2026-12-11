//! Output dispatch for table, JSON, and YAML formats.

pub mod structured;
pub mod table;

use super::*;

fn write_stdout(stdout: &mut dyn Write, text: &str) -> Result<()> {
    match stdout.write_all(text.as_bytes()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Render an inventory to the supplied writers.
pub fn write(
    args: &cli::Args,
    inventory: &Inventory,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<()> {
    match args.output {
        cli::OutputFormat::Table => {
            for warning in &inventory.warnings {
                writeln!(stderr, "warning: {}: {}", warning.code, warning.message)?;
            }
            if inventory.nodes.is_empty() {
                writeln!(stderr, "No nodes found.")?;
            }
            let text = table::render(inventory);
            write_stdout(stdout, &text)
        }
        cli::OutputFormat::Json => {
            let text = structured::json(inventory)?;
            write_stdout(stdout, &text)
        }
        cli::OutputFormat::Yaml => {
            let text = structured::yaml(inventory)?;
            write_stdout(stdout, &text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_prints_warnings_to_stderr_only() {
        let args = cli::Args {
            nodes: vec![],
            output: cli::OutputFormat::Table,
            selector: None,
            context: None,
            kubeconfig: None,
            no_dra: false,
        };
        let inventory = Inventory::new(
            vec![],
            ClusterWide::default(),
            vec![model::Warning {
                code: "dra-unavailable".to_string(),
                message: "missing".to_string(),
            }],
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write(&args, &inventory, &mut stdout, &mut stderr).expect("render");
        assert!(stdout.is_empty());
        assert!(
            String::from_utf8(stderr)
                .unwrap()
                .contains("warning: dra-unavailable")
        );
    }

    #[test]
    fn machine_warnings_stay_in_the_document() {
        let args = cli::Args {
            nodes: vec![],
            output: cli::OutputFormat::Json,
            selector: None,
            context: None,
            kubeconfig: None,
            no_dra: false,
        };
        let inventory = Inventory::new(
            vec![],
            ClusterWide::default(),
            vec![model::Warning {
                code: "dra-unavailable".to_string(),
                message: "missing".to_string(),
            }],
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write(&args, &inventory, &mut stdout, &mut stderr).expect("render");
        assert!(stderr.is_empty());
        let json: json::Value = json::from_slice(&stdout).expect("json");
        assert_eq!(json["warnings"][0]["code"], "dra-unavailable");
    }
}
