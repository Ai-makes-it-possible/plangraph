//! The durable authorization for one attempt to start a named feeder pick.

use super::{Pick, Sealed};
use crate::run::{
    record::{run_dir, valid_run_id},
    record_file::{read_bytes, ReadError},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Booking {
    pub sealed: Sealed,
    pub run: String,
    pub status: PathBuf,
    pub epoch: u64,
    pub revision: String,
    pub definition: String,
    pub refused: bool,
}

impl Booking {
    /// Name the one current authorization for a pick in the feeder's state.
    pub fn path(state: &Path, id: &str) -> Result<PathBuf, String> {
        if !valid_run_id(id) {
            return Err("invalid pick id".into());
        }
        Ok(state.join(format!("start-pick-{id}.json")))
    }

    /// Read the exact named booking, including its original sealed selection.
    pub fn read(state: &Path, id: &str) -> Result<Option<Self>, String> {
        let file = match read_bytes(&Self::path(state, id)?) {
            Ok(bytes) => bytes,
            Err(ReadError::Missing) => return Ok(None),
            Err(ReadError::Invalid) => return Err("pick_booking_unreadable".into()),
        };
        let mut row: Self = serde_json::from_slice(&file).map_err(|_| "pick_booking_invalid")?;
        row.sealed = row.sealed.open()?;
        if row.sealed.pick.as_ref().is_none_or(|pick| pick.id != id)
            || !valid_run_id(&row.run)
            || !row
                .status
                .ends_with(format!("status-pick-{}/status.txt", row.run))
        {
            return Err("pick_booking_invalid".into());
        }
        Ok(Some(row))
    }

    /// Return the selection already verified by the store or booking reader.
    pub fn pick(&self) -> &Pick {
        self.sealed.pick.as_ref().expect("booking has a pick")
    }

    /// Read the booking for the exact sealed card handed to native admission.
    pub fn authorize(state: &Path, card: &Value) -> Result<Option<Self>, String> {
        let Some(run) = card.get("feeder_pick_run") else {
            return Ok(None);
        };
        let id = card["batch_id"].as_str().ok_or("pick_booking_missing")?;
        let booking = Self::read(state, id)?.ok_or("pick_booking_missing")?;
        if booking.refused || *run != booking.run || *card != booking.card() {
            return Err("pick launch differs from its booking".into());
        }
        booking.check_journal(state)?;
        Ok(Some(booking))
    }

    /// Verify that the exact booking is present in the feeder's start journal.
    pub fn check_journal(&self, state: &Path) -> Result<(), String> {
        let bytes = read_bytes(&state.join("starts.jsonl")).map_err(|_| "pick_start_unbooked")?;
        let starts = bytes
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .filter(|row| {
                row["event"] == "start"
                    && row["run_id"] == self.run
                    && row["pick_id"] == self.pick().id
                    && row["status_path"] == json!(self.status)
            });
        if starts.count() != 1 {
            return Err("pick_start_unbooked".into());
        }
        Ok(())
    }

    /// Carry the dispatch identity alongside the immutable writer card.
    pub fn card(&self) -> Value {
        let mut card = self.pick().card.clone();
        card["feeder_pick_run"] = json!(self.run);
        card
    }

    /// Match an owner result to this attempt, report directory and selected roster.
    pub fn matches(&self, row: &Value) -> bool {
        row["run_id"] == self.run
            && row["writer_status_path"] == json!(self.status)
            && row["feeder_pick_id"] == self.pick().id
            && row["item_keys"] == self.pick().card["item_keys"]
    }
}

/// Reserve a report name containing the identical owner run ID even across retries.
pub fn status_path(state: &Path, run: &str) -> Result<PathBuf, String> {
    Ok(run_dir(state, run)
        .map_err(|error| error.to_string())?
        .join(format!("reviews/status-pick-{run}/status.txt")))
}

/// Check the run binding of a pick report. Older feeder report names use path-only permission.
pub fn status_matches(path: &Path, run: Option<&str>) -> bool {
    report_run(path).is_none_or(|booked| Some(booked) == run)
}

/// Recognize a named pick's report even before the owner has published its lane.
pub fn report_run(path: &Path) -> Option<&str> {
    path.parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("status-pick-"))
        .filter(|booked| valid_run_id(booked))
}

/// Use the same local feeder state for the launcher and the placed registration.
pub fn state(home: &Path) -> PathBuf {
    home.join(".local/state/plangraph/feeder")
}
