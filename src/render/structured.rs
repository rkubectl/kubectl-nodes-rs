//! JSON and YAML serialization of the normalized inventory.

use crate::error::{Error, Result};
use crate::model::Inventory;

/// Serialize the inventory as pretty JSON with a trailing newline.
pub fn json(inventory: &Inventory) -> Result<String> {
    let mut text = serde_json::to_string_pretty(inventory)
        .map_err(|error| Error::Render(error.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// Serialize the inventory as YAML with a trailing newline.
pub fn yaml(inventory: &Inventory) -> Result<String> {
    let mut text =
        serde_saphyr::to_string(inventory).map_err(|error| Error::Render(error.to_string()))?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClusterWide, NodeInventory};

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
            ClusterWide::default(),
            vec![],
        )
    }

    #[test]
    fn json_round_trips() {
        let inventory = minimal();
        let text = json(&inventory).expect("json");
        let parsed: Inventory = serde_json::from_str(&text).expect("parse json");
        assert_eq!(parsed, inventory);
        assert!(text.contains("\"schemaVersion\""));
    }

    #[test]
    fn yaml_round_trips() {
        let inventory = minimal();
        let text = yaml(&inventory).expect("yaml");
        let parsed: Inventory = serde_saphyr::from_str(&text).expect("parse yaml");
        assert_eq!(parsed, inventory);
        assert!(text.contains("schemaVersion"));
    }
}
