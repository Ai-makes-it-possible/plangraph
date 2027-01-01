//! Private evidence from the computer registry reader.

use crate::hosts::HostRegistry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, io, path::Path};

pub const REGISTRY: &str = "hosts.json";
pub const FIELD: &str = "settings_loads";
pub const SSH_OPTION: &str = "--settings-receipts";
const CLOCK_SKEW_SECONDS: i64 = 5;
// The placement sampler runs every minute. This allows a delayed tick and collection.
const PLACEMENT_MAX_AGE_SECONDS: i64 = 120;
const PLACEMENT_RECEIPT: &str = "placement-shadow/settings-receipt.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    WriterPlacementV1,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    source: Source,
    pub file: String,
    pub host: String,
    pub at: i64,
    /// Start of the collection that accepted the answer, in collector Unix nanoseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    collection_started_at: Option<i64>,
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

/// The collector's order, followed by the answer time and freshness as tie-breakers.
pub type AnswerOrder = (Option<i64>, i64, bool);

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

/// Publish the limits used in the local computer's writer placement sample.
pub(crate) fn write_placement(
    state: &Path,
    host: &str,
    at: u64,
    mem_floor_mb: u64,
    max_writers: u64,
) -> io::Result<()> {
    let receipt = Receipt {
        source: Source::WriterPlacementV1,
        file: REGISTRY.into(),
        host: host.into(),
        at: i64::try_from(at).map_err(io::Error::other)?,
        collection_started_at: None,
        stale: false,
        values: [("mem_floor_mb", mem_floor_mb), ("max_writers", max_writers)]
            .into_iter()
            .map(|(name, value)| Reading {
                key: ["hosts", host, "caps", name].map(str::to_owned).into(),
                value,
            })
            .collect(),
    };
    crate::run::record_io::atomic_write_private(
        &state.join(PLACEMENT_RECEIPT),
        &serde_json::to_vec(&receipt)?,
    )
}

/// Read the last answer from the placement service, with its original timestamp.
pub fn read_placement(state: &Path, now: i64) -> Option<Receipt> {
    let value = crate::run::record_file::read_json(&state.join(PLACEMENT_RECEIPT)).ok()?;
    Receipt::decode(&value, value["host"].as_str()?, now)
}

impl Receipt {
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
        receipt.stale |= now.saturating_sub(receipt.at) > PLACEMENT_MAX_AGE_SECONDS;
        receipt
            .values
            .retain(|reading| registry_host(&receipt.file, &reading.key) == Some(host));
        (!receipt.values.is_empty()).then_some(receipt)
    }

    /// Order answers by the collector's clock while retaining the peer's answer time.
    pub fn answer_order(&self) -> AnswerOrder {
        (self.collection_started_at, self.at, !self.stale)
    }

    /// Bind the reporting computer to its SSH route without filtering the current keys.
    pub fn bound_to(mut self, expected: &str, registry: &HostRegistry) -> Option<Self> {
        let host = registry.resolve(&self.host)?;
        self.collection_started_at = None;
        (host.id == registry.resolve(expected)?.id).then(|| self.with_host(&host.id))
    }

    /// Keep keys still in the registry under the computer's current id.
    pub fn resolved(mut self, registry: &HostRegistry) -> Option<Self> {
        let host = registry.resolve(&self.host)?;
        self.values.retain(|reading| match reading.key.as_slice() {
            [_, _, section, key, role] if section == "warmup" && key == "ramp_mb" => {
                host.warmup.ramp_mb.contains_key(role)
            }
            [_, _, ..] => true,
            _ => false,
        });
        (!self.values.is_empty()).then(|| self.with_host(&host.id))
    }

    /// Keep the receipt and its keys under the same canonical computer id.
    fn with_host(mut self, host: &str) -> Self {
        host.clone_into(&mut self.host);
        for reading in &mut self.values {
            if let Some(id) = reading.key.get_mut(1) {
                host.clone_into(id);
            }
        }
        self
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

/// Keep the latest answer per key and make only answers to the newest collection fresh.
pub fn history(
    previous: impl IntoIterator<Item = Receipt>,
    current: impl IntoIterator<Item = Receipt>,
    started: i64,
    latest: i64,
) -> BTreeMap<String, Vec<Receipt>> {
    let old = previous.into_iter().map(|mut load| {
        load.stale |= load.collection_started_at != Some(latest);
        load
    });
    let current = current.into_iter().map(|mut load| {
        load.collection_started_at = Some(started);
        load.stale |= started < latest;
        load
    });
    latest_by_host(old.chain(current))
}

/// Put the latest answer for each key in its computer's private envelope.
pub fn latest_by_host(loads: impl IntoIterator<Item = Receipt>) -> BTreeMap<String, Vec<Receipt>> {
    let mut readings = BTreeMap::new();
    for mut load in loads {
        for reading in std::mem::take(&mut load.values) {
            let key = (load.file.clone(), load.host.clone(), reading.key.clone());
            let answer = readings.entry(key).or_insert_with(|| load.clone());
            if answer.values.is_empty() || load.answer_order() >= answer.answer_order() {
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

    fn answer(at: i64, value: u64) -> Receipt {
        let encoded = json!({"source":"writer_placement_v1","file":"hosts.json","host":"near","at":at,
            "values":[{"key":["hosts","near","caps","max_runs"],"value":value}]});
        Receipt::decode(&encoded, "near", at).unwrap()
    }

    #[test]
    fn settings_receipt_registry_scope_rejects_peers_and_unused_caps() {
        let mut encoded = json!({"source":"writer_placement_v1","file":"hosts.json","host":"near","at":20,"values":[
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
        let mut legacy = encoded.clone();
        legacy.as_object_mut().unwrap().remove("source");
        assert!(Receipt::decode(&legacy, "near", 20).is_none());
        encoded["interval_seconds"] = 300.into();
        assert!(Receipt::decode(&encoded, "near", 20).is_none());
    }

    /// An older completion keeps the later collection's value and answer time.
    #[test]
    fn settings_receipt_older_collection_keeps_newer_answers_fresh() {
        let previous = history([], [answer(21, 4)], 21, 21);
        let older = history(previous["near"].clone(), [answer(19, 2)], 20, 21);
        let latest = &older["near"][0];
        assert_eq!(latest.at, 21);
        assert_eq!(latest.values[0].value, 4);
        assert!(!latest.stale);
        let unanswered = history(previous["near"].clone(), [], 22, 22);
        assert!(unanswered["near"][0].stale);
    }

    /// A fast answer must still expire if the next collection gets no answer.
    #[test]
    fn settings_receipt_clock_skew_does_not_order_collections() {
        let fast = history([], [answer(24, 4)], 20, 20);
        let silent = history(fast["near"].clone(), [], 21, 21);
        assert!(silent["near"][0].stale);
        assert_eq!(silent["near"][0].at, 24);
    }

    /// A slow peer's answer stays fresh when an earlier collection finishes later.
    #[test]
    fn settings_receipt_slow_peer_does_not_lose_its_later_answer() {
        let slow = history([], [answer(18, 4)], 22, 22);
        for answers in [vec![], vec![answer(20, 2)]] {
            let older = history(slow["near"].clone(), answers, 21, 22);
            assert!(!older["near"][0].stale);
            assert_eq!(older["near"][0].at, 18);
            assert_eq!(older["near"][0].values[0].value, 4);
        }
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
            let encoded = json!({"source":"writer_placement_v1","file":"hosts.json","host":"near","at":20,"values":[
                {"key":["hosts","near","caps","mem_floor_mb"],"value":invalid}
            ]});
            assert!(Receipt::decode(&encoded, "near", 20).is_none(), "{encoded}");
        }
    }
}
