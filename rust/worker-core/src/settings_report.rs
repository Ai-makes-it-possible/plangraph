//! Public receipts for configuration already loaded by a scheduled service.

pub mod hide;
pub mod list;
pub mod read;

use crate::private_words::PrivateWords;
use list::{List, Source};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

const CATALOGUE: &str = include_str!("../../../configuration/settings-page.toml");
static SOURCES: LazyLock<Option<List>> = LazyLock::new(|| List::parse(CATALOGUE).ok());

/// The bundled catalogue entry used by the feeder to choose its native writer model.
pub const FEEDER_MODEL_KEY: [&str; 4] = ["providers", "cx", "model_policy", "current"];

/// A local receipt of one successfully loaded file, including its content digest.
#[derive(Debug, Serialize)]
pub struct Load {
    #[serde(flatten)]
    pub public: PublicLoad,
    pub digest: String,
}

/// The allowlist of fields that may leave a receipt in web data.
#[derive(Debug, Deserialize, Serialize)]
pub struct PublicLoad {
    pub file: String,
    pub host: String,
    pub at: i64,
    pub interval_seconds: i64,
    pub values: Vec<Reading>,
}

/// A public setting from a load. Key segments remain separate even when one contains a dot.
#[derive(Debug, Deserialize, Serialize)]
pub struct Reading {
    pub key: Vec<String>,
    pub value: String,
}

/// Publish the bytes a service already loaded, using its parsed JSON when available.
pub fn capture(
    file: &str,
    text: &str,
    json: Option<&Value>,
    host: &str,
    at: i64,
    interval_seconds: i64,
    words: &PrivateWords,
) -> Option<Load> {
    let source = source(file)?;
    let leaves = match json {
        Some(value) if source.format == list::Format::Json => read::json_values(value),
        _ => read::leaves(source, text, false)?,
    };
    let mut public = PublicLoad {
        file: file.into(),
        host: host.into(),
        at,
        interval_seconds,
        values: leaves
            .into_iter()
            .map(|leaf| Reading {
                key: leaf.key,
                value: leaf.value,
            })
            .collect(),
    };
    if !public.restrict(source, words) {
        return None;
    }
    Some(Load {
        digest: format!("{:x}", Sha256::digest(text.as_bytes())),
        public,
    })
}

/// Read receipts from another process, applying the publishing computer's rules again.
pub fn public_loads(receipts: &Value, words: &PrivateWords) -> Vec<PublicLoad> {
    receipts
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|receipt| {
            let mut load: PublicLoad = serde_json::from_value(receipt.clone()).ok()?;
            let source = source(&load.file)?;
            load.restrict(source, words).then_some(load)
        })
        .collect()
}

/// Reapply the receipt allowlist to an agent inventory, withdrawing receipts without a word list.
pub fn project_inventory(data: &mut Value, words: Option<&PrivateWords>) -> bool {
    let mut changed = false;
    for host in data
        .get_mut("hosts")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let Some(fields) = host.as_object_mut() else {
            continue;
        };
        let Some(receipts) = fields.get_mut("settings_loads") else {
            continue;
        };
        if let Some(words) = words {
            let projected = json!(public_loads(receipts, words));
            changed |= *receipts != projected;
            *receipts = projected;
        } else {
            fields.remove("settings_loads");
            changed = true;
        }
    }
    changed
}

/// The shipped settings catalogue is the allowlist, including its hidden fields.
fn source(file: &str) -> Option<&'static Source> {
    SOURCES
        .as_ref()?
        .source
        .iter()
        .find(|source| source.file == file)
}

/// The safe comparison text for a presence-only key.
pub fn presence(value: Option<&str>) -> &'static str {
    if value.is_some_and(|value| !value.is_empty()) {
        "set"
    } else {
        "not set"
    }
}

impl PublicLoad {
    /// Omit private keys and values outright. An unusable host name cannot identify a load.
    fn restrict(&mut self, source: &Source, words: &PrivateWords) -> bool {
        let share = |text: &str| !hide::private(text) && words.mask(text) == text;
        if !crate::fleet_series::valid_host(&self.host)
            || !share(&self.host)
            || self.at <= 0
            || self.interval_seconds <= 0
        {
            return false;
        }
        let ceiling_key = if self
            .values
            .iter()
            .any(|reading| reading.key == ["writer_places"])
        {
            "writer_places"
        } else {
            "max_writers"
        };
        self.values.retain_mut(|reading| {
            let applied = match source.file.as_str() {
                "hosts.json" | "deploy/feeder/policy.toml" => true,
                "catalog/ai-registry.json" => reading.key == FEEDER_MODEL_KEY,
                "configuration/hosts/example-host.toml" => {
                    reading.key == [ceiling_key] || reading.key == ["pool_slots"]
                }
                _ => false,
            };
            if !applied {
                return false;
            }
            let Some(entry) = source.entry(&reading.key) else {
                return false;
            };
            if entry.hidden
                || entry.not_a_setting.is_some()
                || !reading.key.iter().all(|key| share(key))
            {
                return false;
            }
            if entry.presence_only {
                if !matches!(reading.value.as_str(), "set" | "not set") {
                    reading.value = presence(Some(&reading.value)).into();
                }
                return true;
            }
            share(&reading.value) && reading.value.split(", ").all(share)
        });
        true
    }
}

/// The period of a shipped timer with an OnUnitActiveSec of whole minutes.
pub fn timer_seconds(unit: &str) -> i64 {
    unit.lines()
        .find_map(|line| line.strip_prefix("OnUnitActiveSec="))
        .and_then(|span| span.strip_suffix("min"))
        .and_then(|minutes| minutes.parse::<i64>().ok())
        .and_then(|minutes| minutes.checked_mul(60))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only declared public settings survive; even a hidden value without a private shape is omitted.
    #[test]
    fn settings_loaded_reports_exclude_hidden_paths_and_private_words() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "re:^example-private$").unwrap();
        let words = PrivateWords::read(file.path()).unwrap();
        let text = r#"{"hosts":[{"id":"example","aliases":["plain"],"state_dir":"/srv/example","caps":{"max_writers":2}}],"public_repos":["example-private","example"]}"#;
        let parsed = serde_json::from_str(text).unwrap();
        let load = capture("hosts.json", text, Some(&parsed), "example", 1, 300, &words).unwrap();
        assert_eq!(load.public.values.len(), 1);
        assert_eq!(
            load.public.values[0].key,
            ["hosts", "example", "caps", "max_writers"]
        );
        assert_eq!(load.public.values[0].value, "2");
        assert_eq!(load.digest, format!("{:x}", Sha256::digest(text)));
    }

    /// Stored receipts written by old readers have the same scope as new captures.
    #[test]
    fn settings_loaded_legacy_receipts_keep_only_settings_applied_by_the_reader() {
        let words = tempfile::NamedTempFile::new().unwrap();
        let words = PrivateWords::read(words.path()).unwrap();
        let reports = json!([
            {"file":"catalog/ai-registry.json","host":"example","at":1,"interval_seconds":300,"values":[
                {"key":["providers","cx","model_policy","current"],"value":"example-model"},
                {"key":["routes","l3-implementer","legs"],"value":"example-route"}
            ]},
            {"file":"configuration/hosts/example-host.toml","host":"example","at":1,"interval_seconds":300,"values":[
                {"key":["writer_places"],"value":"2"},
                {"key":["max_writers"],"value":"3"},
                {"key":["pool_slots"],"value":"4"},
                {"key":["traits","cpus"],"value":"5"}
            ]}
        ]);
        let projected = json!(public_loads(&reports, &words));
        assert_eq!(
            projected[0]["values"],
            json!([
                {"key":["providers","cx","model_policy","current"],"value":"example-model"}
            ])
        );
        assert_eq!(
            projected[1]["values"],
            json!([
                {"key":["writer_places"],"value":"2"},
                {"key":["pool_slots"],"value":"4"}
            ])
        );
    }
}
