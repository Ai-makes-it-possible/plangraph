//! The Cargo slot binding of an overlapping successor: saved when the controller confirms the
//! session, and dropped with its lease when the attempt is stopped.

use crate::record_file::read_json;
use pg_worker_core::{cargo_run_target::WriterSlot, run::lifecycle, run::record::run_dir};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn sidecar(state: &Path, role: &str) -> PathBuf {
    state.join("launch").join(format!("{role}.binding.json"))
}

/// The deferred binding of `id`, when the launch left one.
fn deferred(state: &Path, role: &str, id: &str) -> Option<Value> {
    read_json(&sidecar(state, role))
        .ok()
        .filter(|doc| doc["session_id"] == id)
}

/// Save the binding of a confirmed successor as the checkout's placement.
pub(super) fn commit(state: &Path, role: &str, id: &str) -> Result<(), String> {
    let Some(doc) = deferred(state, role, id) else {
        return Ok(());
    };
    let path = doc["path"]
        .as_str()
        .ok_or("deferred Cargo binding has no path")?;
    let saved: Vec<u8> = doc["saved"]
        .as_array()
        .ok_or("deferred Cargo binding has no content")?
        .iter()
        .filter_map(|byte| byte.as_u64().and_then(|byte| u8::try_from(byte).ok()))
        .collect();
    WriterSlot::apply_binding(Path::new(path), &saved)
        .map_err(|error| format!("Cargo slot binding not saved: {error}"))?;
    let _ = fs::remove_file(sidecar(state, role));
    Ok(())
}

/// A stopped attempt gives up its slot: its lifecycle record ends, which releases the lease the
/// supervisor holds, and its binding is never saved.
pub(super) fn settle(state: &Path, role: &str, id: &str) {
    let Some(doc) = deferred(state, role, id) else {
        return;
    };
    let _ = fs::remove_file(sidecar(state, role));
    let Some(run) = doc["run"].as_str() else {
        return;
    };
    let Ok(path) = run_dir(state, run).map(|dir| dir.join("record.json")) else {
        return;
    };
    let Some(record) = read_json(&path).ok() else {
        return;
    };
    if record["status"] == "failed" {
        return;
    }
    let mut after = record.clone();
    after["status"] = json!("failed");
    after["reason"] = json!("launch_unconfirmed");
    after["survivors"] = json!([]);
    let _ = lifecycle::publish_recovered(state, &path, &record, &after);
}

#[cfg(test)]
#[path = "lifecycle_binding_tests.rs"]
mod tests;
