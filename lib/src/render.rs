//! Output dispatch for table, JSON, and YAML formats.

pub mod structured;
pub mod table;

use super::*;

impl cli::Args {
    /// Render an inventory to the supplied writers.
    pub fn write(
        &self,
        inventory: &Inventory,
        stdout: &mut dyn io::Write,
        stderr: &mut dyn io::Write,
    ) -> anyhow::Result<()> {
        match self.output {
            cli::OutputFormat::Table => {
                for warning in &inventory.warnings {
                    writeln!(stderr, "warning: {}: {}", warning.code, warning.message)?;
                }
                if inventory.nodes.is_empty() {
                    writeln!(stderr, "No nodes found.")?;
                }
                let text = inventory.render_table(&self.group_by, self.include_extended);
                Self::write_stdout(stdout, &text)
            }
            cli::OutputFormat::Json => {
                let text = inventory.to_json()?;
                Self::write_stdout(stdout, &text)
            }
            cli::OutputFormat::Yaml => {
                let text = inventory.to_yaml()?;
                Self::write_stdout(stdout, &text)
            }
        }
    }

    fn write_stdout(stdout: &mut dyn io::Write, text: &str) -> anyhow::Result<()> {
        match stdout.write_all(text.as_bytes()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            Err(error) => Err(error.into()),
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
            group_by: cli::GroupBy::default(),
            no_dra: false,
            include_extended: false,
        };
        let inventory = Inventory::new(
            vec![],
            default(),
            vec![model::Warning {
                code: "dra-unavailable".to_string(),
                message: "missing".to_string(),
            }],
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        args.write(&inventory, &mut stdout, &mut stderr)
            .expect("render");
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
            group_by: cli::GroupBy::default(),
            no_dra: false,
            include_extended: false,
        };
        let inventory = Inventory::new(
            vec![],
            default(),
            vec![model::Warning {
                code: "dra-unavailable".to_string(),
                message: "missing".to_string(),
            }],
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        args.write(&inventory, &mut stdout, &mut stderr)
            .expect("render");
        assert!(stderr.is_empty());
        let json: json::Value = json::from_slice(&stdout).expect("json");
        assert_eq!(json["warnings"][0]["code"], "dra-unavailable");
    }
}
