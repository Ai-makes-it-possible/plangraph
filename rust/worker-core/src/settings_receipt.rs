//! Private evidence from the computer registry reader.

use crate::hosts::HostRegistry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const REGISTRY: &str = "hosts.json";
pub const FIELD: &str = "settings_loads";
pub const SSH_OPTION: &str = "--settings-receipts";
const CLOCK_SKEW_SECONDS: i64 = 5;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub file: String,
    pub host: String,
    pub at: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    pub values: Vec<Reading>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub key: Vec<String>,
    pub value: u64,
}

/// The relative paths of numeric limits read from a host's registry row.
const LIMITS: &[&[&str]] = &[
    &["caps", "max_runs"],
    &["caps", "max_writers"],
    &["caps", "max_seats"],
    &["caps", "max_sessions"],
    &["caps", "mem_floor_mb"],
    &["session_mb"],
    &["warmup", "warmup_s"],
    &["warmup", "ramp_mb", "implement"],
    &["warmup", "ramp_mb", "review"],
    &["warmup", "ramp_mb", "research"],
    &["warmup", "ramp_mb", "orchestrate"],
    &["warmup", "ramp_mb", "session"],
];

pub fn registry_host<'a>(file: &str, key: &'a [String]) -> Option<&'a str> {
    let [table, host, limit @ ..] = key else {
        return None;
    };
    (file == REGISTRY && table == "hosts" && LIMITS.iter().any(|parts| limit == *parts))
        .then_some(host.as_str())
}

impl Receipt {
    pub fn registry(row: &Value, at: i64) -> Option<Self> {
        let host = row["id"].as_str()?;
        let values: Vec<_> = LIMITS
            .iter()
            .filter_map(|path| {
                let value = path
                    .iter()
                    .try_fold(row, |node, part| node.get(*part))?
                    .as_u64()?;
                let key = ["hosts", host]
                    .iter()
                    .chain(path.iter())
                    .map(|part| (*part).into())
                    .collect();
                Some(Reading { key, value })
            })
            .collect();
        (!values.is_empty()).then(|| Self {
            file: REGISTRY.into(),
            host: host.into(),
            at,
            stale: false,
            values,
        })
    }

    /// Accept only readings from the named computer, allowing five seconds of clock skew.
    pub fn decode(value: &Value, host: &str, now: i64) -> Option<Self> {
        let mut receipt: Self = serde_json::from_value(value.clone()).ok()?;
        if !crate::fleet_series::valid_host(host)
            || receipt.host != host
            || receipt.at <= 0
            || receipt.at > now.saturating_add(CLOCK_SKEW_SECONDS)
            || receipt.file != REGISTRY
        {
            return None;
        }
        receipt
            .values
            .retain(|reading| registry_host(&receipt.file, &reading.key) == Some(host));
        (!receipt.values.is_empty()).then_some(receipt)
    }

    /// Keep keys still in the registry under the computer's current id.
    pub fn resolved(mut self, registry: &HostRegistry) -> Option<Self> {
        let host = registry.resolve(&self.host)?;
        self.values.retain_mut(|reading| {
            let Some([_, id, limit @ ..]) = reading.key.get_mut(..) else {
                return false;
            };
            if let [section, key, role] = limit {
                if section == "warmup"
                    && key == "ramp_mb"
                    && !host.warmup.ramp_mb.contains_key(role)
                {
                    return false;
                }
            }
            id.clone_from(&host.id);
            true
        });
        self.host.clone_from(&host.id);
        (!self.values.is_empty()).then_some(self)
    }
}

/// Read the private envelope independently of the masked agent rows.
pub fn inventory(data: &Value, now: i64) -> impl Iterator<Item = Receipt> + '_ {
    data[FIELD]
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(move |(host, loads)| {
            loads
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |value| Receipt::decode(value, host, now))
        })
}

/// Keep the newest answer per key and mark unanswered keys older than this collection stale.
pub fn history(
    previous: impl IntoIterator<Item = Receipt>,
    current: impl IntoIterator<Item = Receipt>,
    collected_at: i64,
) -> BTreeMap<String, Vec<Receipt>> {
    let old = previous.into_iter().map(|mut load| {
        load.stale |= load.at < collected_at;
        load
    });
    let mut readings = BTreeMap::new();
    for mut load in old.chain(current) {
        for reading in std::mem::take(&mut load.values) {
            let key = (load.file.clone(), load.host.clone(), reading.key.clone());
            let answer = readings.entry(key).or_insert_with(|| load.clone());
            if answer.values.is_empty() || (load.at, !load.stale) >= (answer.at, !answer.stale) {
                *answer = Receipt {
                    values: vec![reading],
                    ..load.clone()
                };
            }
        }
    }
    let mut hosts = BTreeMap::<String, Vec<Receipt>>::new();
    for answer in readings.into_values() {
        hosts.entry(answer.host.clone()).or_default().push(answer);
    }
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_receipt_registry_scope_rejects_peers_and_unused_caps() {
        let mut encoded = json!({"file":"hosts.json","host":"near","at":20,"values":[
            {"key":["hosts","near","caps","mem_floor_mb"],"value":512},
            {"key":["hosts","far","caps","mem_floor_mb"],"value":1024},
            {"key":["hosts","near","caps","arbitrary"],"value":4}
        ]});
        let own = Receipt::decode(&encoded, "near", 20).unwrap();
        assert_eq!(own.values.len(), 1);
        assert_eq!(own.values[0].value, 512);
        assert!(Receipt::decode(&encoded, "far", 20).is_none());
        assert_eq!(Receipt::decode(&encoded, "near", 15).unwrap().at, 20);
        assert!(Receipt::decode(&encoded, "near", 14).is_none());
        encoded["interval_seconds"] = 300.into();
        assert!(Receipt::decode(&encoded, "near", 20).is_none());
    }

    #[test]
    fn settings_receipt_older_collection_keeps_newer_answers_fresh() {
        let load = |at, value| {
            Receipt::registry(&json!({"id":"near","caps":{"max_runs":value}}), at).unwrap()
        };
        let previous = load(21, 4);
        let older = history([previous.clone()], [load(19, 2)], 20);
        let latest = &older["near"][0];
        assert_eq!(latest.at, 21);
        assert_eq!(latest.values[0].value, 4);
        assert!(!latest.stale);
        let unanswered = history([previous], [], 22);
        assert!(unanswered["near"][0].stale);
    }

    #[test]
    fn settings_receipt_only_decodes_unsigned_integer_values() {
        for invalid in [
            json!("private text"),
            json!("512"),
            json!(-1),
            json!(1.0),
            json!(true),
            Value::Null,
        ] {
            let encoded = json!({"file":"hosts.json","host":"near","at":20,"values":[
                {"key":["hosts","near","caps","mem_floor_mb"],"value":invalid}
            ]});
            assert!(Receipt::decode(&encoded, "near", 20).is_none(), "{encoded}");
        }
    }
}
