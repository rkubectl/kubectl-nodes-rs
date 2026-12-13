//! JSON and YAML serialization of the normalized inventory.

use super::*;

impl Inventory {
    /// Serialize the inventory as pretty JSON with a trailing newline.
    pub fn to_json(&self) -> Result<String> {
        let mut text =
            json::to_string_pretty(self).map_err(|error| Error::Render(error.to_string()))?;
        text.push('\n');
        Ok(text)
    }

    /// Serialize the inventory as YAML with a trailing newline.
    pub fn to_yaml(&self) -> Result<String> {
        let mut text =
            serde_saphyr::to_string(self).map_err(|error| Error::Render(error.to_string()))?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> Inventory {
        Inventory::new(
            vec![NodeInventory {
                name: "node-a".to_string(),
                uid: "uid".to_string(),
                status: "Ready".to_string(),
                schedulable: true,
                conditions: vec![],
                faults: vec![],
                resources: vec![],
                dra_devices: vec![],
                pending_claims: vec![],
            }],
            default(),
            vec![],
        )
    }

    #[test]
    fn json_round_trips() {
        let inventory = minimal();
        let text = inventory.to_json().expect("json");
        let parsed: Inventory = json::from_str(&text).expect("parse json");
        assert_eq!(parsed, inventory);
        assert!(text.contains("\"schemaVersion\""));
    }

    #[test]
    fn yaml_round_trips() {
        let inventory = minimal();
        let text = inventory.to_yaml().expect("yaml");
        let parsed: Inventory = serde_saphyr::from_str(&text).expect("parse yaml");
        assert_eq!(parsed, inventory);
        assert!(text.contains("schemaVersion"));
    }
}
