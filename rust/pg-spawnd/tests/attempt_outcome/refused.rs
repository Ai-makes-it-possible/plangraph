//! The attempt row of a run that was refused before it started.

use super::{call, spawn_attempt_delivery};
use serde_json::{json, Value};
use std::fs;

/// A refusal before the start has no start time. The keeper refuses a row without one and a
/// refused delivery is never sent again, so the run would keep no row at all.
#[test]
fn a_run_refused_before_its_start_gets_a_zero_length_row() {
    let state = tempfile::tempdir().unwrap();
    let ended = chrono::Utc::now().timestamp();
    let record = json!({
        "run_id": "run-refused", "host": "workstation", "role": "review", "status": "refused",
        "exit_code": 2, "ended": ended, "reason": "host_memory_floor"
    });
    let output = call("project-spawn-attempt", &record);
    assert!(output.status.success());
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["started"], json!(ended));
    assert_eq!(row["ended"], json!(ended));

    let directory = state.path().join("runs/run-refused");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("record.json"), record.to_string()).unwrap();
    spawn_attempt_delivery::check_rows(
        state.path(),
        &[json!({
            "attempt_id": "run-refused", "role": "review", "host": "workstation",
            "harness": "unwitnessed", "leg": "unwitnessed", "task_class": "adhoc",
            "exit_class": "contract_defect"
        })],
    );
}
