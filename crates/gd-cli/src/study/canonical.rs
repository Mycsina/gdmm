use gd_data::provenance::sha256_hex;
use serde::{Deserialize, Serialize};

/// A validated lowercase SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CanonicalHash(String);

impl CanonicalHash {
    pub fn parse(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(format!(
                "SHA-256 digest must be exactly 64 lowercase hexadecimal characters, got {value:?}"
            ));
        }
        Ok(Self(value))
    }

    pub fn digest(bytes: &[u8]) -> Self {
        Self(sha256_hex(bytes))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CanonicalHash {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Serialize as deterministic, whitespace-free JSON.
///
/// Object keys are sorted lexicographically at every depth. Array order is
/// semantic and is preserved. Scalars use `serde_json`'s stable JSON encoder.
pub fn canonical_json_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let value = serde_json::to_value(value)
        .map_err(|error| format!("serialize value for canonical JSON: {error}"))?;
    let mut output = Vec::new();
    write_value(&value, &mut output)?;
    Ok(output)
}

pub fn canonical_json_hash<T: Serialize>(value: &T) -> Result<CanonicalHash, String> {
    canonical_json_bytes(value).map(|bytes| CanonicalHash::digest(&bytes))
}

fn write_value(value: &serde_json::Value, output: &mut Vec<u8>) -> Result<(), String> {
    match value {
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => serde_json::to_writer(output, value)
            .map_err(|error| format!("encode canonical JSON scalar: {error}")),
        serde_json::Value::Array(values) => {
            output.push(b'[');
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                write_value(value, output)?;
            }
            output.push(b']');
            Ok(())
        }
        serde_json::Value::Object(values) => {
            output.push(b'{');
            let mut entries = values.iter().collect::<Vec<_>>();
            entries.sort_unstable_by_key(|(key, _)| *key);
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                serde_json::to_writer(&mut *output, key)
                    .map_err(|error| format!("encode canonical JSON object key: {error}"))?;
                output.push(b':');
                write_value(value, output)?;
            }
            output.push(b'}');
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_order_does_not_change_hash_but_array_order_does() {
        let left = serde_json::json!({"z": 1, "nested": {"b": 2, "a": 3}, "a": [1, 2]});
        let right = serde_json::json!({"a": [1, 2], "nested": {"a": 3, "b": 2}, "z": 1});
        let reordered_array = serde_json::json!({"a": [2, 1], "nested": {"a": 3, "b": 2}, "z": 1});

        assert_eq!(
            canonical_json_hash(&left).unwrap(),
            canonical_json_hash(&right).unwrap()
        );
        assert_ne!(
            canonical_json_hash(&left).unwrap(),
            canonical_json_hash(&reordered_array).unwrap()
        );
        assert_eq!(
            String::from_utf8(canonical_json_bytes(&left).unwrap()).unwrap(),
            r#"{"a":[1,2],"nested":{"a":3,"b":2},"z":1}"#
        );
    }

    #[test]
    fn hash_parser_rejects_uppercase_short_and_non_hex_values() {
        assert!(CanonicalHash::parse("a".repeat(64)).is_ok());
        assert!(CanonicalHash::parse("A".repeat(64)).is_err());
        assert!(CanonicalHash::parse("a".repeat(63)).is_err());
        assert!(CanonicalHash::parse("g".repeat(64)).is_err());
    }
}
