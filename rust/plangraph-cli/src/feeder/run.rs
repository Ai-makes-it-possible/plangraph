//! Run inventory consumed by the writer feeder.
use super::null_default;
use pg_worker_core::writer_start::{self, Unbuilt};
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
    pub run_kind: String,
    #[serde(default, deserialize_with = "null_default")]
    pub leg_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub files: Vec<String>,
    /// Every item of a batch run; empty for a run of one item.
    #[serde(default, deserialize_with = "null_default")]
    pub item_keys: Vec<String>,
    /// Epochs acquired by this run, as opposed to claims supplied by the caller.
    #[serde(default)]
    pub keeper_owned_epochs: Value,
    /// The writer still owns its items while waiting without a host place.
    #[serde(default, deserialize_with = "null_default")]
    pub writer_place_released: bool,
    /// The writer supervisor's current reason for parking the run.
    #[serde(default)]
    pub capacity_wait: Value,
    /// The checkout the run works in, which names its work drive.
    #[serde(default)]
    pub cwd: Value,
    /// The state and result of the run's checks.
    #[serde(default)]
    pub fast_checks: Value,
    /// Set once a check program of the run was launched and ended; a later one does not undo it.
    #[serde(default)]
    pub first_check_ended: Value,
    /// The run's build placement, which names its build drive.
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
    /// Whether this run holds feeder writer capacity and scope, including controllers.
    pub fn writer(&self) -> bool {
        !self.diagnostic()
            && pg_worker_core::run::record::holds_writer_place(&self.role, &self.status)
    }
    /// What this run adds to a drive's demand: see [`writer_start::build_to_come`].
    pub fn build_to_come(&self) -> Option<Unbuilt> {
        if self.diagnostic() {
            return None;
        }
        writer_start::build_to_come(
            &self.role,
            &self.run_kind,
            &self.status,
            &self.first_check_ended,
            &self.fast_checks,
            &self.cwd,
            &self.cargo_build,
        )
    }
}

/// A writer's build is to come until it has built, on the drives it names.
#[test]
fn a_build_is_to_come_on_the_writers_drives_until_the_writer_has_built() {
    let run = |fields: Value| {
        let mut row = serde_json::json!({"role":"implement", "status":"running"});
        row.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value::<Run>(row).unwrap()
    };
    let unnamed = Some(Unbuilt::default());
    assert_eq!(run(serde_json::json!({})).build_to_come(), unnamed);
    let building = serde_json::json!({"cwd":"/work-a/run", "cargo_build":{"mount":"/build-b"}});
    let drives = Some(Unbuilt {
        cwd: Some("/work-a/run".into()),
        build: Some("/build-b".into()),
    });
    assert_eq!(run(building).build_to_come(), drives);
    // A record from before the mark: passed checks say the writer built, others do not.
    for (status, to_come) in [
        ("passed", None),
        ("failed", unnamed.clone()),
        ("running", unnamed),
    ] {
        let older = serde_json::json!({"fast_checks":{"status":status}});
        assert_eq!(run(older).build_to_come(), to_come, "{status}");
    }
    let retry = serde_json::json!({"fast_checks":{"status":"running"}, "first_check_ended":true});
    assert_eq!(run(retry).build_to_come(), None);
    assert_eq!(
        run(serde_json::json!({"role":"review"})).build_to_come(),
        None
    );
}
