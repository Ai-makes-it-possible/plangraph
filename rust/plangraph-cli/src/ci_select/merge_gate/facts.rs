//! The strict facts wire and stage-local record validation.

use pg_worker_core::gate_path_tables::is_evidence_text;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::{collections::BTreeSet, fmt};

const FACT_KEYS: [&str; 12] = [
    "head_sha_at_check",
    "head_sha_now",
    "required_checks",
    "ci_checks",
    "seats",
    "writer_families",
    "changed_paths",
    "tier",
    "plan_key",
    "item_key",
    "preflight_present",
    "main_changed_production_paths",
];

/// Decode all values with serde_json's 127-container limit and reject duplicate decoded keys.
pub(super) fn decode(text: &str) -> Option<Value> {
    let mut decoder = serde_json::Deserializer::from_str(text);
    let value = Unique.deserialize(&mut decoder).ok()?;
    decoder.end().ok()?;
    Some(value)
}

/// Visit nested values through the same duplicate-rejecting decoder.
struct Unique;

impl<'de> DeserializeSeed<'de> for Unique {
    type Value = Value;

    /// Parse every member even if the decision will never inspect it.
    fn deserialize<D: de::Deserializer<'de>>(self, decoder: D) -> Result<Value, D::Error> {
        decoder.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Unique {
    type Value = Value;

    /// Describe the wire accepted at this layer.
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("strict JSON with unique object keys")
    }

    /// Preserve a JSON null.
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    /// Keep booleans distinct from numbers.
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    /// Preserve a signed JSON integer.
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    /// Preserve an unsigned JSON integer.
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    /// Reject numbers outside the finite decoder's domain.
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("nonfinite number"))
    }

    /// Keep decoded Unicode strings.
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    /// Decode each array member recursively.
    fn visit_seq<A: SeqAccess<'de>>(self, mut array: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = array.next_element_seed(Unique)? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    /// Reject duplicates at every depth, including equivalent JSON escapes.
    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = object.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(de::Error::custom("duplicate key"));
            }
            values.insert(key, object.next_value_seed(Unique)?);
        }
        Ok(Value::Object(values))
    }
}

/// Verify the outer facts shape independently of all semantic checks.
pub(super) fn valid_shape(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    let pair = object.get("required_review_pair");
    pair.is_none_or(Value::is_boolean)
        && object.len() == FACT_KEYS.len() + usize::from(pair.is_some())
        && FACT_KEYS.iter().all(|field| object.contains_key(*field))
}

/// Validate field names without validating values before their stage.
fn exact_keys(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key))
    })
}

/// Decode the entire array as printable evidence strings.
pub(super) fn strings(value: &Value) -> Option<Vec<&str>> {
    value
        .as_array()?
        .iter()
        .map(|value| value.as_str().filter(|text| is_evidence_text(text)))
        .collect()
}

/// Whether all members are distinct.
pub(super) fn unique<T: Ord>(values: &[T]) -> bool {
    values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

/// A CI record whose schema and value types are checked.
pub(super) struct Check<'a> {
    pub(super) name: &'a str,
    pub(super) head: &'a str,
    pub(super) status: &'a str,
    pub(super) conclusion: &'a str,
}

/// Validate every CI record shape before considering any individual outcome.
pub(super) fn checks(value: &Value) -> Option<Vec<Check<'_>>> {
    let checks = value
        .as_array()?
        .iter()
        .map(|check| {
            if !exact_keys(check, &["name", "head_sha", "status", "conclusion"]) {
                return None;
            }
            Some(Check {
                name: check["name"].as_str()?,
                head: check["head_sha"].as_str()?,
                status: check["status"].as_str()?,
                conclusion: check["conclusion"].as_str()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!checks.is_empty()).then_some(checks)
}

/// Verify seat record field sets, leaving each value to its decision stage.
pub(super) fn seats(value: &Value) -> Option<&[Value]> {
    let seats = value.as_array()?;
    (!seats.is_empty()
        && seats
            .iter()
            .all(|seat| exact_keys(seat, &["family", "verdict", "pinned", "open_findings"])))
    .then_some(seats)
}

/// Check the one- or two-component PLAN key grammar and its reserved word.
pub(super) fn plan_key(key: &str) -> bool {
    /// A single key component must be a nonplaceholder ASCII identifier.
    fn component(text: &str) -> bool {
        !text.is_empty()
            && !text.eq_ignore_ascii_case("UNKNOWN")
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    }
    key.split_once(':').map_or_else(
        || component(key),
        |(scope, key)| component(scope) && component(key),
    )
}
