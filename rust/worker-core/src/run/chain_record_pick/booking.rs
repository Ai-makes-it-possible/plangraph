//! The durable authorization for one attempt to start a named feeder pick.

use super::{Pick, Sealed};
use crate::run::{
    record::{run_dir, valid_run_id},
    record_file::read_bytes,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

mod dispatch;
pub use dispatch::{lock_batch, Dispatch};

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
    #[serde(default)]
    pub unsent: bool,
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
        Ok(Self::read_attempt(state, id)?.map(|(row, _)| row))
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
        if booking.unsent
            || booking.refused
            || *run != booking.run
            || *card != booking.card()
            || !card["batch_steps"].is_object()
            || !matches!(booking.pick().items.as_slice(), [item] if card["item_keys"] == json!([item.key]))
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::chain_record_pick::{Item, Spec};
    use std::fs;

    const ID: &str = "run-pick";
    const RUN: &str = "run-fixture";
    const ITEM: &str = "demo:ONE";

    /// Construct a sealed booking for the supplied roster.
    fn booked(state: &Path, keys: &[&str]) -> Booking {
        let now = chrono::DateTime::from_timestamp(1_760_000_000, 0).unwrap();
        Booking {
            sealed: Sealed::new(
                now,
                Ok(Pick {
                    id: ID.into(),
                    items: keys
                        .iter()
                        .map(|key| Item {
                            key: (*key).into(),
                            epoch: 10,
                            revision: "before-claim".into(),
                        })
                        .collect(),
                    spec: Spec {
                        path: "docs/specs/ONE.md".into(),
                        digest: "fixture".into(),
                        commit: "1".repeat(40),
                    },
                    made: now.timestamp(),
                    valid_until: now.timestamp() + 60,
                    wish: "demo:WISH".into(),
                    card: json!({
                        "batch_id": ID, "item_keys": keys,
                        "batch_steps": {"base": "1".repeat(40), "writer_cap": 1}
                    }),
                    brief: "fixture".into(),
                }),
            ),
            run: RUN.into(),
            status: status_path(state, RUN).unwrap(),
            epoch: 10,
            revision: "before-claim".into(),
            definition: "fixture".into(),
            refused: false,
            unsent: false,
        }
    }

    /// Authorize only the exact singleton with one matching start and a sendable booking.
    #[test]
    fn exact_booking_requires_the_sealed_singleton_and_journal() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let mut booking = booked(state, &[ITEM]);
        let card = booking.card();
        let path = Booking::path(state, ID).unwrap();
        let journal = state.join("starts.jsonl");
        let event = json!({
            "event": "start", "pick_id": ID, "run_id": RUN, "status_path": booking.status,
        });

        assert!(Booking::authorize(state, &booking.pick().card)
            .unwrap()
            .is_none());
        assert_eq!(
            Booking::authorize(state, &card).err().as_deref(),
            Some("pick_booking_missing")
        );
        fs::write(&path, serde_json::to_vec(&booking).unwrap()).unwrap();
        assert_eq!(
            Booking::authorize(state, &card).err().as_deref(),
            Some("pick_start_unbooked")
        );
        fs::write(&journal, format!("{event}\n{event}\n")).unwrap();
        assert_eq!(
            Booking::authorize(state, &card).err().as_deref(),
            Some("pick_start_unbooked")
        );
        fs::write(&journal, format!("{event}\n")).unwrap();
        assert_eq!(Booking::authorize(state, &card).unwrap().unwrap().run, RUN);

        let mut changed = card.clone();
        changed["batch_steps"]["writer_cap"] = json!(2);
        assert!(Booking::authorize(state, &changed).is_err());
        changed = card.clone();
        changed["feeder_pick_run"] = json!("run-other");
        assert!(Booking::authorize(state, &changed).is_err());

        booking.unsent = true;
        fs::write(&path, serde_json::to_vec(&booking).unwrap()).unwrap();
        assert!(Booking::authorize(state, &card).is_err());
        booking.unsent = false;
        booking.refused = true;
        fs::write(&path, serde_json::to_vec(&booking).unwrap()).unwrap();
        assert!(Booking::authorize(state, &card).is_err());

        let multiple = booked(state, &[ITEM, "demo:TWO"]);
        fs::write(&path, serde_json::to_vec(&multiple).unwrap()).unwrap();
        assert!(Booking::authorize(state, &multiple.card()).is_err());
    }

    /// Put the exact dispatch identity in the start journal before native entry.
    #[cfg(target_os = "linux")]
    fn journal(state: &Path, booking: &Booking) {
        let event = json!({"event":"start","pick_id":ID,"run_id":booking.run,
            "status_path":booking.status});
        fs::write(state.join("starts.jsonl"), format!("{event}\n")).unwrap();
    }

    /// A pre-bound old card loses authorization when retry wins the native batch lock.
    #[cfg(target_os = "linux")]
    #[test]
    fn dispatch_recovery_fences_an_already_bound_card() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let mut original = booked(state, &[ITEM]);
        let batch = lock_batch(state, ID).unwrap();
        journal(state, &original);
        Booking::mark_history(state, ID).unwrap();
        original.save_dispatch(state, Dispatch::Armed).unwrap();
        let old_card = original.card();
        assert!(Booking::authorize(state, &old_card).unwrap().is_some());
        assert!(lock_batch(state, ID).is_err());
        assert_eq!(
            original.retry_epoch(state, Some(Dispatch::Armed), |_| false),
            Ok(10)
        );
        original.archive(state).unwrap();
        let mut next = booked(state, &[ITEM]);
        next.run = "run-replacement".into();
        next.status = status_path(state, &next.run).unwrap();
        journal(state, &next);
        next.save_dispatch(state, Dispatch::Armed).unwrap();
        drop(batch);

        let _native = lock_batch(state, ID).unwrap();
        assert!(Booking::enter_registration(state, &old_card).is_err());
        Booking::enter_registration(state, &next.card()).unwrap();
        assert!(Booking::enter_registration(state, &next.card()).is_err());
        assert!(Booking::has_history(state, ID).unwrap());
    }

    /// Native entry without release evidence holds the original attempt.
    #[cfg(target_os = "linux")]
    #[test]
    fn entered_dispatch_replays_only_the_acknowledged_owner() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let mut booking = booked(state, &[ITEM]);
        let _native = lock_batch(state, ID).unwrap();
        journal(state, &booking);
        booking.save_dispatch(state, Dispatch::Armed).unwrap();
        Booking::enter_registration(state, &booking.card()).unwrap();
        let (_, phase) = Booking::read_attempt(state, ID).unwrap().unwrap();
        assert_eq!(phase, Some(Dispatch::Entered));
        assert!(booking
            .retry_epoch(state, phase, |_| false)
            .unwrap_err()
            .contains("unknown"));
        let dir = run_dir(state, RUN).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let owner = json!({"run_id":RUN,"writer_status_path":booking.status,"feeder_pick_id":ID,
            "item_keys":[ITEM],"status":"running","batch_steps_file":"fixture"});
        fs::write(dir.join("record.json"), owner.to_string()).unwrap();
        assert_eq!(booking.released_owner(state).unwrap(), None);
        fs::write(dir.join("batch-handoff.json"), b"true").unwrap();
        assert_eq!(booking.released_owner(state).unwrap(), Some(owner));
    }

    /// A registration that failed before any claim existed is retryable; claim evidence holds it.
    #[cfg(target_os = "linux")]
    #[test]
    fn aborted_registration_frees_the_attempt_only_without_claim_evidence() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let mut booking = booked(state, &[ITEM]);
        let _native = lock_batch(state, ID).unwrap();
        journal(state, &booking);
        booking.save_dispatch(state, Dispatch::Armed).unwrap();
        Booking::enter_registration(state, &booking.card()).unwrap();
        let dir = run_dir(state, RUN).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("pending-batch-claim.json"), b"{}").unwrap();
        assert!(booking
            .abort_registration(state, state)
            .unwrap_err()
            .contains("claim evidence"));
        let (_, phase) = Booking::read_attempt(state, ID).unwrap().unwrap();
        assert_eq!(phase, Some(Dispatch::Entered));
        fs::remove_file(dir.join("pending-batch-claim.json")).unwrap();
        booking.abort_registration(state, state).unwrap();
        let (_, phase) = Booking::read_attempt(state, ID).unwrap().unwrap();
        assert_eq!(phase, Some(Dispatch::Armed));
        assert_eq!(booking.retry_epoch(state, phase, |_| false), Ok(10));
    }
}
