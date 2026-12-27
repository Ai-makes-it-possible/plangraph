//! Public receipts for configuration already loaded by a scheduled service.

pub mod hide;
pub mod list;
pub mod read;

use crate::private_words::PrivateWords;
use list::{List, Source};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

const CATALOGUE: &str = include_str!("../../../configuration/settings-page.toml");
static SOURCES: LazyLock<Option<List>> = LazyLock::new(|| List::parse(CATALOGUE).ok());

/// One successfully loaded file, named as it is in the settings catalogue.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Load {
    pub file: String,
    pub host: String,
    pub at: i64,
    pub interval_seconds: i64,
    pub digest: String,
    pub values: Vec<Reading>,
}

/// A public setting from a load. Key segments remain separate even when one contains a dot.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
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
    let mut load = Load {
        file: file.into(),
        host: host.into(),
        at,
        interval_seconds,
        digest: format!("{:x}", Sha256::digest(text.as_bytes())),
        values: leaves
            .into_iter()
            .map(|leaf| Reading {
                key: leaf.key,
                value: leaf.value,
            })
            .collect(),
    };
    load.restrict(source, words).then_some(load)
}

/// Read receipts from another process, applying the publishing computer's rules again.
pub fn public_loads(receipts: &Value, words: &PrivateWords) -> Vec<Load> {
    receipts
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|receipt| {
            let mut load: Load = serde_json::from_value(receipt.clone()).ok()?;
            let source = source(&load.file)?;
            load.restrict(source, words).then_some(load)
        })
        .collect()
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

impl Load {
    /// Omit private keys and values outright. An unusable host name cannot identify a load.
    fn restrict(&mut self, source: &Source, words: &PrivateWords) -> bool {
        let share = |text: &str| !hide::private(text) && words.mask(text) == text;
        if !crate::fleet_series::valid_host(&self.host)
            || !share(&self.host)
            || self.at <= 0
            || self.interval_seconds <= 0
            || self.digest.len() != 64
            || !self.digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return false;
        }
        self.values.retain_mut(|reading| {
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
        assert_eq!(load.values.len(), 1);
        assert_eq!(
            load.values[0].key,
            ["hosts", "example", "caps", "max_writers"]
        );
        assert_eq!(load.values[0].value, "2");
        assert_eq!(load.digest, format!("{:x}", Sha256::digest(text)));
    }
}
