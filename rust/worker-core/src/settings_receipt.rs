//! Private evidence from the setting's actual reader.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const REGISTRY: &str = "hosts.json";
pub const POLICY: &str = "deploy/feeder/policy.toml";
pub const MODEL: &str = "catalog/ai-registry.json";
pub const PROFILE: &str = "configuration/hosts/example-host.toml";
pub const SITE: &str = "examples/site.toml.example";
pub const MODEL_KEY: [&str; 4] = ["providers", "cx", "model_policy", "current"];
pub const CLEANUP_RECEIPT: &str = ".local/state/plangraph/lane-cleanup-settings.json";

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
    pub value: String,
}

impl Reading {
    pub fn new<const N: usize>(key: [&str; N], value: impl ToString) -> Self {
        Self {
            key: key.map(str::to_owned).into(),
            value: value.to_string(),
        }
    }
}

impl Receipt {
    pub fn new(file: &str, host: &str, at: i64, values: Vec<Reading>) -> Self {
        Self {
            file: file.into(),
            host: host.into(),
            at,
            stale: false,
            values,
        }
    }

    /// A receipt is evidence only when the transport names the same computer and reader.
    pub fn from_row(row: &Value, files: &[&str]) -> Vec<Self> {
        let Some(host) = row["host"]
            .as_str()
            .filter(|host| crate::fleet_series::valid_host(host))
        else {
            return Vec::new();
        };
        row["settings_loads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| Self::decode(value, host, files))
            .collect()
    }

    pub fn decode(value: &Value, host: &str, files: &[&str]) -> Option<Self> {
        let mut receipt: Self = serde_json::from_value(value.clone()).ok()?;
        if !crate::fleet_series::valid_host(host)
            || receipt.host != host
            || receipt.at <= 0
            || !files.contains(&receipt.file.as_str())
        {
            return None;
        }
        // These checks describe what the producers apply. Export privacy is evaluated separately.
        let current_places = receipt
            .values
            .iter()
            .any(|reading| reading.key == ["writer_places"]);
        receipt.values.retain(|reading| match receipt.file.as_str() {
            REGISTRY => reading.key == ["hosts", host, "caps", "mem_floor_mb"],
            MODEL => reading.key == MODEL_KEY,
            PROFILE => reading.key == ["pool_slots"]
                || reading.key == [if current_places { "writer_places" } else { "max_writers" }],
            SITE => reading.key == ["lane_cleanup", "max_deletes"]
                || reading.key == ["lane_cleanup", "protected_branches"],
            POLICY => !matches!(reading.key.as_slice(), [table, id] if table == "max_writers" && id != host),
            _ => false,
        });
        Some(receipt)
    }
}

#[cfg(test)]
#[test]
fn settings_receipt_registry_scope_rejects_peers_and_unused_caps() {
    let registry = Receipt::new(
        REGISTRY,
        "near",
        20,
        vec![
            Reading::new(["hosts", "near", "caps", "mem_floor_mb"], 512),
            Reading::new(["hosts", "far", "caps", "mem_floor_mb"], 1024),
            Reading::new(["hosts", "near", "caps", "max_writers"], 4),
        ],
    );
    let mut encoded = serde_json::to_value(registry).unwrap();
    let own = Receipt::decode(&encoded, "near", &[REGISTRY]).unwrap();
    assert_eq!(own.values.len(), 1);
    assert_eq!(own.values[0].value, "512");
    assert!(Receipt::decode(&encoded, "far", &[REGISTRY]).is_none());
    encoded["interval_seconds"] = 300.into();
    assert!(Receipt::decode(&encoded, "near", &[REGISTRY]).is_none());
}
