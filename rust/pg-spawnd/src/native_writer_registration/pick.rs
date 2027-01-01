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
    bind_booked(
        &booking::state(Path::new(&home)),
        state,
        card,
        prompt,
        request,
    )
}

/// Bind against the bookings kept in `booking_state`.
fn bind_booked(
    booking_state: &Path,
    state: &Path,
    card: &Value,
    prompt: &str,
    request: &mut Value,
) -> Result<(), String> {
    let booked = Booking::authorize(booking_state, card)?.ok_or("pick_booking_missing")?;
    if !cfg!(target_os = "linux")
        || request["start"] != true
        || booked.brief() != prompt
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

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::run::chain_record_pick::{Item, Pick, Sealed, Spec};

    const ID: &str = "run-pick";
    const RUN: &str = "run-booked";
    const ITEM: &str = "demo:ONE";

    /// Book a pick the way the feeder does: the selection's brief names the selection's report
    /// path, and the launch hands the spawner the booking's own brief with the attempt's path.
    fn booked(booking_state: &Path, state: &Path) -> (Booking, String) {
        let selection_status = "/selection/reports/status.json";
        let brief = format!("Report to {selection_status} when done.");
        let now = chrono::Utc::now();
        let booking = Booking {
            sealed: Sealed::new(
                now,
                Ok(Pick {
                    id: ID.into(),
                    items: vec![Item {
                        key: ITEM.into(),
                        epoch: 1,
                        revision: "r".into(),
                    }],
                    spec: Spec {
                        path: "docs/specs/ONE.md".into(),
                        digest: "d".into(),
                        commit: "1".repeat(40),
                    },
                    made: now.timestamp(),
                    valid_until: now.timestamp() + 60,
                    wish: "demo:WISH".into(),
                    card: json!({
                        "batch_id": ID, "item_keys": [ITEM], "run_kind": "native-codex",
                        "repo": "r", "base_ref": "main",
                        "writer_status_path": selection_status,
                        "batch_steps": {"base": "1".repeat(40), "writer_cap": 1},
                    }),
                    brief,
                }),
            ),
            run: RUN.into(),
            status: booking::status_path(state, RUN).unwrap(),
            pins: vec![booking::Pin {
                epoch: 1,
                revision: "r".into(),
                definition: "d".into(),
            }],
            refused: false,
            unsent: false,
        };
        std::fs::write(
            Booking::path(booking_state, ID).unwrap(),
            serde_json::to_vec(&booking).unwrap(),
        )
        .unwrap();
        let start = json!({"event":"start","pick_id":ID,"run_id":RUN,"status_path":booking.status});
        std::fs::write(booking_state.join("starts.jsonl"), format!("{start}\n")).unwrap();
        let launched = booking.brief();
        (booking, launched)
    }

    /// The prompt of a real named launch is the booking's brief with the attempt's report path; the
    /// sealed brief of the selection names another path and is not what the spawner is given.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_named_launch_binds_with_the_brief_it_was_booked_with() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let booking_state = dir.path().join("booking");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&booking_state).unwrap();
        let (booking, launched) = booked(&booking_state, &state);
        assert_ne!(launched, booking.pick().brief);
        let request = || json!({"start": true, "record": {"repo": "r", "base_ref": "main"}});

        let mut bound = request();
        bind_booked(
            &booking_state,
            &state,
            &booking.card(),
            &launched,
            &mut bound,
        )
        .unwrap();
        assert_eq!(bound["record"]["run_id"], RUN);
        assert_eq!(bound["record"]["feeder_pick_id"], ID);

        let mut sealed = request();
        assert_eq!(
            bind_booked(
                &booking_state,
                &state,
                &booking.card(),
                &booking.pick().brief,
                &mut sealed
            )
            .unwrap_err(),
            "pick launch differs from its booking"
        );

        let mut changed = request();
        let edited = format!("{launched} Also do something else.");
        assert_eq!(
            bind_booked(
                &booking_state,
                &state,
                &booking.card(),
                &edited,
                &mut changed
            )
            .unwrap_err(),
            "pick launch differs from its booking"
        );
    }
}
