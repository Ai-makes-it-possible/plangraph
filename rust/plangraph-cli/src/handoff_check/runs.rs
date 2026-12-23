//! The spawner's run records of this computer (`<state>/runs/run-*/record.json`), read only.

use super::hosts::Hosts;
use pg_worker_core::{
    run::{
        record::{RecordError, RunRecord},
        review_signal::is_origin_copy,
    },
    session_live::{record_life, Life},
};
use serde_json::Value;
use std::{fs, path::Path};

pub(super) struct Runs {
    pub rows: Vec<Value>,
    /// Every record could be read. Without that, a run that is not found is unknown.
    pub complete: bool,
}

/// The id of a record without its `run-` prefix.
pub(super) fn short(row: &Value) -> &str {
    let id = row["run_id"].as_str().unwrap_or_default();
    id.strip_prefix("run-").unwrap_or(id)
}

impl Runs {
    pub fn load(state: &Path) -> Self {
        let mut runs = Self {
            rows: Vec::new(),
            complete: true,
        };
        let Ok(entries) = fs::read_dir(state.join("runs")) else {
            runs.complete = false;
            return runs;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                runs.complete = false;
                continue;
            };
            if !entry.file_name().to_string_lossy().starts_with("run-") {
                continue;
            }
            match RunRecord::read_path(entry.path().join("record.json")) {
                Ok(record) => runs.rows.push(record.to_value()),
                Err(RecordError::Unknown) => {}
                Err(_) => runs.complete = false,
            }
        }
        runs
    }
}

/// Whether the run is queued or running. Processes are only probed for records of runs on
/// this computer: a copy of another computer's record is believed as it stands.
pub(super) fn is_live(row: &Value, hosts: &Hosts) -> bool {
    matches!(row["status"].as_str(), Some("queued" | "running"))
        && (is_origin_copy(row)
            || !hosts.is_local(row["host"].as_str().unwrap_or_default())
            || record_life(row, &|_| false) != Life::Dead)
}
