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
    /// The result of the run's build checks; a finished one has passed or failed.
    #[serde(default)]
    pub fast_checks: Value,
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
    /// Whether this writer's build still has to take room on the drive at `mount`. A run that
    /// names no drive is counted on every drive.
    pub fn build_to_come(&self, mount: &std::path::Path) -> bool {
        let built = matches!(
            self.fast_checks["status"].as_str(),
            Some("passed" | "failed")
        );
        let drive = self.cargo_build["mount"].as_str();
        self.writer() && !built && drive.is_none_or(|own| std::path::Path::new(own) == mount)
    }
}

/// A writer's build is to come until its checks pass or fail, on its own drive when it names one.
#[test]
fn a_build_is_to_come_on_the_writers_drive_until_its_checks_finish() {
    let drive = std::path::Path::new("/work-a");
    let run = |fields: Value| {
        let mut row = serde_json::json!({"role":"implement", "status":"running"});
        row.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value::<Run>(row).unwrap()
    };
    assert!(run(serde_json::json!({})).build_to_come(drive));
    let building = serde_json::json!({"fast_checks":{"status":"running"},
        "cargo_build":{"mount":"/work-a"}});
    assert!(run(building.clone()).build_to_come(drive));
    assert!(!run(building).build_to_come(std::path::Path::new("/work-b")));
    for status in ["passed", "failed"] {
        let done = serde_json::json!({"fast_checks":{"status":status}});
        assert!(!run(done).build_to_come(drive), "{status}");
    }
    assert!(!run(serde_json::json!({"role":"review"})).build_to_come(drive));
}
