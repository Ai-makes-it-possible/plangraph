//! Run inventory consumed by the writer feeder.
use super::null_default;
use pg_worker_core::writer_start;
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;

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
    /// The result of the run's build checks; a finished one has passed or failed.
    #[serde(default)]
    pub fast_checks: Value,
    /// Set once the run's first check has ended; a later check that runs does not undo it.
    #[serde(default)]
    pub first_check_ended: Value,
    /// The run's build placement, which names its work drive.
    #[serde(default)]
    pub cargo_build: Value,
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
    /// What this run adds to a drive's demand: see [`writer_start::build_to_come`].
    pub fn build_to_come(&self) -> Option<Option<PathBuf>> {
        if !self.writer() {
            return None;
        }
        writer_start::build_to_come(
            &self.role,
            &self.status,
            &self.fast_checks,
            &self.first_check_ended,
            &self.cargo_build,
        )
    }
}

/// A writer's build is to come until its first check has ended, on its own drive when it names
/// one.
#[test]
fn a_build_is_to_come_on_the_writers_drive_until_its_first_check_has_ended() {
    let run = |fields: Value| {
        let mut row = serde_json::json!({"role":"implement", "status":"running"});
        row.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value::<Run>(row).unwrap()
    };
    assert_eq!(run(serde_json::json!({})).build_to_come(), Some(None));
    let building = serde_json::json!({"fast_checks":{"status":"running"},
        "cargo_build":{"mount":"/work-a"}});
    let drive = Some(Some(PathBuf::from("/work-a")));
    assert_eq!(run(building).build_to_come(), drive);
    for status in ["passed", "failed"] {
        let done = serde_json::json!({"fast_checks":{"status":status}});
        assert_eq!(run(done).build_to_come(), None, "{status}");
    }
    let retry = serde_json::json!({"fast_checks":{"status":"running"}, "first_check_ended":true});
    assert_eq!(run(retry).build_to_come(), None);
    assert_eq!(
        run(serde_json::json!({"role":"review"})).build_to_come(),
        None
    );
}
