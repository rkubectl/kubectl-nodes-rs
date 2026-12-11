//! Kubernetes quantity parsing, exact arithmetic, and wire-format helpers.
//!
//! `k8s_quantity::Quantity` is the ledger's quantity type. The helpers here add
//! contextual errors and the serde contract used by the normalized model.

use crate::error::{Error, Result};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity as ApiQuantity;
pub use k8s_quantity::Quantity;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

/// Parse a Kubernetes quantity string with a contextual error.
pub fn parse(value: &str, context: impl Into<String>) -> Result<Quantity> {
    value.parse::<Quantity>().map_err(|source| Error::Quantity {
        context: context.into(),
        value: value.to_string(),
        source,
    })
}

/// Convert a quantity from the Kubernetes API type.
pub fn from_api(value: &ApiQuantity, context: impl Into<String>) -> Result<Quantity> {
    Quantity::try_from(value).map_err(|source| Error::Quantity {
        context: context.into(),
        value: value.0.clone(),
        source,
    })
}

/// Add two quantities with a contextual alignment-limit error.
pub fn add(left: &Quantity, right: &Quantity, context: &str) -> Result<Quantity> {
    left.clone()
        .checked_add(right.clone())
        .ok_or_else(|| Error::QuantityArithmetic {
            context: context.to_string(),
        })
}

/// Subtract two quantities with a contextual alignment-limit error.
pub fn sub(left: &Quantity, right: &Quantity, context: &str) -> Result<Quantity> {
    left.clone()
        .checked_sub(right.clone())
        .ok_or_else(|| Error::QuantityArithmetic {
            context: context.to_string(),
        })
}

/// Subtract and clamp the result at zero.
pub fn sub_clamped(left: &Quantity, right: &Quantity, context: &str) -> Result<Quantity> {
    Ok(sub(left, right, context)?.max(Quantity::from(0)))
}

/// Sum quantities, defaulting to zero for an empty iterator.
pub fn sum<I>(values: I, context: &str) -> Result<Quantity>
where
    I: IntoIterator<Item = Quantity>,
{
    values
        .into_iter()
        .try_fold(Quantity::default(), |total, value| {
            add(&total, &value, context)
        })
}

/// Add a quantity into a resource map.
pub fn add_to(
    map: &mut BTreeMap<String, Quantity>,
    name: &str,
    value: Quantity,
    context: &str,
) -> Result<()> {
    match map.get(name) {
        Some(existing) => {
            let total = add(existing, &value, context)?;
            map.insert(name.to_string(), total);
        }
        None => {
            map.insert(name.to_string(), value);
        }
    }
    Ok(())
}

/// Keep the larger of the map value and the supplied quantity.
pub fn max_into(map: &mut BTreeMap<String, Quantity>, name: &str, value: Quantity) {
    let replace = match map.get(name) {
        Some(existing) => value > *existing,
        None => true,
    };
    if replace {
        map.insert(name.to_string(), value);
    }
}

/// The zero quantity.
pub fn zero() -> Quantity {
    Quantity::from(0)
}

/// Serde helpers for a single quantity serialized as its wire string.
pub mod wire {
    use super::*;

    pub fn serialize<S>(value: &Quantity, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> std::result::Result<Quantity, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        raw.parse::<Quantity>().map_err(serde::de::Error::custom)
    }
}

/// Serde helpers for a map of capacity keys to quantities.
pub mod wire_map {
    use super::*;

    pub fn serialize<S>(
        value: &BTreeMap<String, Quantity>,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let raw: BTreeMap<String, String> = value
            .iter()
            .map(|(key, quantity)| (key.clone(), quantity.to_string()))
            .collect();
        raw.serialize(serializer)
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> std::result::Result<BTreeMap<String, Quantity>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = BTreeMap::<String, String>::deserialize(deserializer)?;
        raw.into_iter()
            .map(|(key, value)| {
                value
                    .parse::<Quantity>()
                    .map(|quantity| (key, quantity))
                    .map_err(serde::de::Error::custom)
            })
            .collect()
    }
}

/// Test-only helper that exercises the alignment-limit error mapping.
#[cfg(test)]
fn require(value: Option<Quantity>, context: &str) -> Result<Quantity> {
    value.ok_or_else(|| Error::QuantityArithmetic {
        context: context.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct Sample {
        #[serde(with = "wire")]
        amount: Quantity,
        #[serde(with = "wire_map")]
        capacities: BTreeMap<String, Quantity>,
    }

    #[test]
    fn numeric_equality_and_canonical_display() {
        for (left, right, display) in [
            ("0.5", "500m", "500m"),
            ("1.5Gi", "1536Mi", "1536Mi"),
            ("1024Mi", "1Gi", "1Gi"),
            ("1e3", "1k", "1e3"),
            ("1000m", "1", "1"),
            ("0", "0", "0"),
        ] {
            let left: Quantity = left.parse().expect("left quantity");
            let right: Quantity = right.parse().expect("right quantity");
            assert_eq!(left, right);
            assert_eq!(left.to_string(), display);
        }
    }

    #[test]
    fn checked_arithmetic_and_clamping() {
        let two: Quantity = "2".parse().expect("two");
        let half: Quantity = "500m".parse().expect("half");
        assert_eq!(add(&two, &half, "test").expect("add").to_string(), "2500m");
        assert_eq!(sub(&two, &half, "test").expect("sub").to_string(), "1500m");

        let free = sub_clamped(&half, &two, "free").expect("clamped");
        assert_eq!(free, Quantity::from(0));

        let empty = sum(std::iter::empty(), "sum").expect("empty sum");
        assert_eq!(empty, Quantity::from(0));
        let total = sum([two.clone(), half.clone()], "sum").expect("sum");
        assert_eq!(total, add(&two, &half, "sum").expect("add"));
    }

    #[test]
    fn arithmetic_failure_maps_to_contextual_error() {
        let error = require(None, "node-a/cpu").expect_err("forced failure");
        assert!(error.to_string().contains("node-a/cpu"));
        assert!(matches!(error, Error::QuantityArithmetic { .. }));
    }

    #[test]
    fn invalid_input_is_rejected_with_context() {
        let error = parse("not-a-quantity", "node-a/memory").expect_err("invalid quantity");
        assert!(error.to_string().contains("node-a/memory"));
        assert!(matches!(error, Error::Quantity { .. }));
    }

    #[test]
    fn maps_accumulate_and_keep_maximums() {
        let mut map = BTreeMap::new();
        add_to(&mut map, "cpu", "500m".parse().unwrap(), "cpu").unwrap();
        add_to(&mut map, "cpu", "250m".parse().unwrap(), "cpu").unwrap();
        assert_eq!(map["cpu"].to_string(), "750m");

        max_into(&mut map, "cpu", "1".parse().unwrap());
        assert_eq!(map["cpu"].to_string(), "1");
        max_into(&mut map, "cpu", "500m".parse().unwrap());
        assert_eq!(map["cpu"].to_string(), "1");
    }

    #[test]
    fn json_and_yaml_round_trip_quantities() {
        let sample = Sample {
            amount: "1.5Gi".parse().unwrap(),
            capacities: BTreeMap::from([
                ("memory".to_string(), "80Gi".parse().unwrap()),
                ("count".to_string(), "2".parse().unwrap()),
            ]),
        };

        let json = serde_json::to_string(&sample).expect("json");
        assert!(json.contains("\"1536Mi\""));
        let from_json: Sample = serde_json::from_str(&json).expect("json parse");
        assert_eq!(from_json, sample);

        let yaml = serde_saphyr::to_string(&sample).expect("yaml");
        let from_yaml: Sample = serde_saphyr::from_str(&yaml).expect("yaml parse");
        assert_eq!(from_yaml, sample);
    }
}
