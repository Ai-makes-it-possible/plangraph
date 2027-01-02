//! Bind the placed native run and its release to the feeder's booked attempt.

use pg_worker_core::run::chain_record_pick::booking::{self, Booking};
use serde_json::{json, Value};
use std::{path::Path, time::Instant};

/// Install the already-booked identity before the native claim can be taken.
pub(super) fn bind(
    state: &Path,
    card: &Value,
    prompt: &str,
    request: &mut Value,
) -> Result<(), String> {
    if card.get("feeder_pick_run").is_none() {
        if request["record"].get("feeder_pick_id").is_some() {
            return Err("pick_booking_missing".into());
        }
        return Ok(());
    }
    let home = std::env::var_os("HOME").ok_or("pick_booking_missing")?;
    let booked = Booking::authorize(&booking::state(Path::new(&home)), card)?
        .ok_or("pick_booking_missing")?;
    if !cfg!(target_os = "linux")
        || request["start"] != true
        || booked.pick().brief != prompt
        || booked.pick().card["run_kind"] != "native-codex"
        || booked.status != booking::status_path(state, &booked.run)?
    {
        return Err("pick launch differs from its booking".into());
    }
    let record = &mut request["record"];
    if record["repo"] != card["repo"] || record["base_ref"] != card["base_ref"] {
        return Err("pick launch differs from card.repo or card.base_ref".into());
    }
    record["run_id"] = json!(booked.run);
    record["feeder_pick_id"] = json!(booked.pick().id);
    record["push_ref"] = card["push_ref"].clone();
    record["writer_status_path"] = json!(booked.status);
    record["review_dir"] = json!(booked.status.parent());
    Ok(())
}

/// Check the placed claim or first handoff using the feeder's authoritative readers.
pub(super) fn check(state: &Path, record: &Value, phase: &str, end: Instant) -> Result<(), String> {
    let Some(id) = record["feeder_pick_id"].as_str() else {
        return Ok(());
    };
    let run = record["run_id"].as_str().ok_or("pick run id missing")?;
    let time = end
        .saturating_duration_since(Instant::now())
        .as_secs()
        .min(30);
    if time == 0 {
        return Err(pg_spawnd::lane_launch::ADMISSION_TIMEOUT.into());
    }
    let mut command = std::process::Command::new("plangraph");
    command
        .args(["batch", "admit", "--check-pick", id, run])
        .arg(state)
        .arg(phase)
        .arg(time.to_string())
        .stdin(std::process::Stdio::null());
    let output = pg_worker_core::host_command::capture_with_environment_until(&mut command, end)
        .map_err(|error| format!("pick {phase} check unavailable: {error}"))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(format!("pick {phase} check unavailable"));
        }
        return Err(reason.into());
    }
    Ok(())
}

/// Bind the owner-assigned report path without altering the selected writer instructions.
pub(super) fn report(record: &Value, launch: &mut Value) -> Result<(), String> {
    if !record["feeder_pick_id"].is_string() {
        return Ok(());
    }
    let status = record["writer_status_path"]
        .as_str()
        .ok_or("pick report missing")?;
    let directory = Path::new(status)
        .parent()
        .ok_or("pick report directory missing")?;
    pg_worker_core::run::record_io::ensure_private_dir(directory)
        .map_err(|error| error.to_string())?;
    let prefix = pg_worker_core::writer_batch_input::PREFIX;
    let prompt = launch["prompt"]
        .as_str()
        .and_then(|text| text.strip_prefix(prefix))
        .ok_or("pick brief has no batch inputs")?;
    let mut input: Value = serde_json::from_str(prompt).map_err(|_| "invalid pick brief")?;
    input["run"]["status_file"] = json!(status);
    launch["prompt"] = json!(format!("{prefix}{input}"));
    launch["card"]["writer_status_path"] = json!(status);
    launch["card"]["review_dir"] = json!(directory);
    Ok(())
}
