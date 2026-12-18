//! Run inventory consumed by the writer feeder.
use super::null_default;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Run {
    #[serde(default, deserialize_with = "null_default")]
    pub run_id: String,
    #[serde(default)]
    pub started: Option<f64>,
    #[serde(default, deserialize_with = "null_default")]
    pub item_key: String,
    #[serde(default, deserialize_with = "null_default")]
    pub host: String,
    #[serde(default, deserialize_with = "null_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_default")]
    pub role: String,
    #[serde(default, deserialize_with = "null_default")]
    pub leg_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub files: Vec<String>,
    /// Every item of a batch run; empty for a run of one item.
    #[serde(default, deserialize_with = "null_default")]
    pub item_keys: Vec<String>,
    /// The writer still owns its items while waiting without a host place.
    #[serde(default, deserialize_with = "null_default")]
    pub writer_place_released: bool,
    /// The writer supervisor's current reason for parking the run.
    #[serde(default)]
    pub capacity_wait: Value,
}

/// A legacy run with a null place marker still holds its writer place.
#[test]
fn null_writer_place_retains_capacity() {
    let run: Run = serde_json::from_value(serde_json::json!({
        "role":"implement", "status":"running", "writer_place_released":null
    }))
    .unwrap();
    assert!(run.writer());
    assert!(!run.writer_place_released);
}
impl Run {
    /// Whether this run works on `key`, as its item or as a member of its batch.
    pub fn holds(&self, key: &str) -> bool {
        self.item_key == key || self.item_keys.iter().any(|k| k == key)
    }
    pub fn active(&self) -> bool {
        !pg_worker_core::run::record::releases_ownership(&self.status)
    }
    pub fn diagnostic(&self) -> bool {
        self.run_id.is_empty()
            && self.item_key.is_empty()
            && self.role.is_empty()
            && self.status == "unknown"
    }
    pub fn writer(&self) -> bool {
        !self.diagnostic() && self.active() && self.role != "review" && self.role != "research"
    }
}
