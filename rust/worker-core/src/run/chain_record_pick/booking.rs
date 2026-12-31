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

/// What was observed of one roster member when the attempt was booked.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub epoch: u64,
    pub revision: String,
    pub definition: String,
}

/// One booking per pick; `pins` is aligned with the items of its pick.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Booking {
    pub sealed: Sealed,
    pub run: String,
    pub status: PathBuf,
    pub pins: Vec<Pin>,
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
        Self::authorize_at(state, card, chrono::Utc::now().timestamp())
    }

    /// Authorize at a given time: a pick past its validity must not start.
    pub fn authorize_at(state: &Path, card: &Value, now: i64) -> Result<Option<Self>, String> {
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
            || booking.pick().items.is_empty()
            || card["item_keys"]
                != json!(booking
                    .pick()
                    .items
                    .iter()
                    .map(|item| &item.key)
                    .collect::<Vec<_>>())
        {
            return Err("pick launch differs from its booking".into());
        }
        if now >= booking.pick().valid_until {
            return Err("pick_expired".into());
        }
        booking.check_journal(state)?;
        Ok(Some(booking))
    }

    /// Verify that the exact booking is present in the feeder's start journal.
    pub fn check_journal(&self, state: &Path) -> Result<(), String> {
        let bytes = read_bytes(&state.join("starts.jsonl")).map_err(|_| "pick_start_unbooked")?;
        let mut booked = 0usize;
        for row in bytes
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .filter(|row| row["status_path"] == json!(self.status))
        {
            match row["event"].as_str() {
                Some("start") if row["run_id"] == self.run && row["pick_id"] == self.pick().id => {
                    booked += 1;
                }
                // A later withdrawn row takes the start back.
                Some("withdrawn") => booked = booked.saturating_sub(1),
                _ => {}
            }
        }
        if booked != 1 {
            return Err("pick_start_unbooked".into());
        }
        Ok(())
    }

    /// Carry the dispatch identity alongside the immutable writer card.
    pub fn card(&self) -> Value {
        let mut card = self.pick().card.clone();
        card["feeder_pick_run"] = json!(self.run);
        // The writer reports to the attempt's own report path, which the owner result must name.
        card["writer_status_path"] = json!(self.status);
        card["review_dir"] = json!(self.status.parent());
        card
    }

    /// The sealed brief with the report path of this attempt in place of the selection's.
    pub fn brief(&self) -> String {
        let pick = self.pick();
        match pick.card["writer_status_path"].as_str() {
            Some(sealed) => pick.brief.replace(sealed, &self.status.to_string_lossy()),
            None => pick.brief.clone(),
        }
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
        let now = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp(), 0).unwrap();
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
            pins: keys
                .iter()
                .map(|_| Pin {
                    epoch: 10,
                    revision: "before-claim".into(),
                    definition: "fixture".into(),
                })
                .collect(),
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

        // A roster is authorized whole, and only with its keys in the sealed order.
        let roster = booked(state, &[ITEM, "demo:TWO"]);
        fs::write(&path, serde_json::to_vec(&roster).unwrap()).unwrap();
        assert!(Booking::authorize(state, &roster.card()).unwrap().is_some());
        let mut reordered = roster.card();
        reordered["item_keys"] = json!(["demo:TWO", ITEM]);
        assert!(Booking::authorize(state, &reordered).is_err());
    }

    /// A start the feeder took back no longer authorizes the booking it belonged to.
    #[test]
    fn a_withdrawn_start_no_longer_authorizes() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let booking = booked(state, &[ITEM]);
        let card = booking.card();
        fs::write(
            Booking::path(state, ID).unwrap(),
            serde_json::to_vec(&booking).unwrap(),
        )
        .unwrap();
        let start = json!({"event":"start","pick_id":ID,"run_id":RUN,"status_path":booking.status});
        let withdrawn = json!({"event":"withdrawn","status_path":booking.status});
        fs::write(
            state.join("starts.jsonl"),
            format!("{start}\n{withdrawn}\n"),
        )
        .unwrap();
        assert_eq!(
            Booking::authorize(state, &card).err().as_deref(),
            Some("pick_start_unbooked")
        );
        fs::write(
            state.join("starts.jsonl"),
            format!("{start}\n{withdrawn}\n{start}\n"),
        )
        .unwrap();
        assert!(Booking::authorize(state, &card).unwrap().is_some());
    }

    /// The card and brief handed to the spawner name the attempt's own report path, which is
    /// the path the owner's result must carry to match the booking.
    #[test]
    fn card_and_brief_name_the_report_path_of_the_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let mut booking = booked(dir.path(), &[ITEM]);
        let sealed = "/reviews/status-run-pick/status.txt";
        let pick = booking.sealed.pick.as_mut().unwrap();
        pick.card["writer_status_path"] = json!(sealed);
        pick.card["review_dir"] = json!("/reviews/status-run-pick");
        pick.brief = format!("report to {sealed} when done");
        let card = booking.card();
        assert_eq!(card["writer_status_path"], json!(booking.status));
        assert_eq!(card["review_dir"], json!(booking.status.parent()));
        assert!(!booking.brief().contains(sealed));
        assert!(booking.brief().contains(&*booking.status.to_string_lossy()));
        let owner = json!({"run_id":RUN,"writer_status_path":card["writer_status_path"],
            "feeder_pick_id":ID,"item_keys":[ITEM]});
        assert!(booking.matches(&owner));
    }

    /// A pick past its validity no longer authorizes a start, whatever its journal says.
    #[test]
    fn an_expired_pick_does_not_authorize() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let booking = booked(state, &[ITEM]);
        let card = booking.card();
        fs::write(
            Booking::path(state, ID).unwrap(),
            serde_json::to_vec(&booking).unwrap(),
        )
        .unwrap();
        let start = json!({"event":"start","pick_id":ID,"run_id":RUN,"status_path":booking.status});
        fs::write(state.join("starts.jsonl"), format!("{start}\n")).unwrap();
        let valid_until = booking.pick().valid_until;
        assert!(Booking::authorize_at(state, &card, valid_until - 1)
            .unwrap()
            .is_some());
        assert_eq!(
            Booking::authorize_at(state, &card, valid_until)
                .err()
                .as_deref(),
            Some("pick_expired")
        );
    }

    /// A stored booking that is torn, for another pick or for a foreign report path is refused.
    #[test]
    fn a_damaged_booking_is_refused_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        assert!(Booking::read(state, ID).unwrap().is_none());
        assert!(Booking::read(state, "../escape").is_err());
        let path = Booking::path(state, ID).unwrap();
        fs::write(&path, b"{").unwrap();
        assert_eq!(
            Booking::read(state, ID).err().as_deref(),
            Some("pick_booking_invalid")
        );
        let good = booked(state, &[ITEM]);
        let mut wrong_pick = serde_json::to_value(&good).unwrap();
        wrong_pick["sealed"]["pick"]["id"] = json!("run-other");
        fs::write(&path, wrong_pick.to_string()).unwrap();
        assert!(Booking::read(state, ID).is_err());
        let mut wrong_status = good;
        wrong_status.status = state.join("reviews/status-pick-run-other/status.txt");
        fs::write(&path, serde_json::to_vec(&wrong_status).unwrap()).unwrap();
        assert_eq!(
            Booking::read(state, ID).err().as_deref(),
            Some("pick_booking_invalid")
        );
    }

    /// An owner result matches only the exact run, report path, pick and roster.
    #[test]
    fn an_owner_result_must_match_every_identity_field() {
        let dir = tempfile::tempdir().unwrap();
        let booking = booked(dir.path(), &[ITEM]);
        let owner = json!({"run_id":RUN,"writer_status_path":booking.status,
            "feeder_pick_id":ID,"item_keys":[ITEM]});
        assert!(booking.matches(&owner));
        for (field, other) in [
            ("run_id", json!("run-other")),
            ("writer_status_path", json!("/elsewhere/status.txt")),
            ("feeder_pick_id", json!("run-other")),
            ("item_keys", json!(["demo:OTHER"])),
        ] {
            let mut changed = owner.clone();
            changed[field] = other;
            assert!(!booking.matches(&changed), "{field}");
        }
    }

    /// Report names bind a run only when they carry the pick prefix.
    #[test]
    fn report_names_bind_only_pick_runs() {
        let named = Path::new("/state/runs/run-a/reviews/status-pick-run-a/status.txt");
        assert_eq!(report_run(named), Some("run-a"));
        assert!(status_matches(named, Some("run-a")));
        assert!(!status_matches(named, Some("run-b")));
        assert!(!status_matches(named, None));
        let older = Path::new("/state/reviews/status-run-a/status.txt");
        assert_eq!(report_run(older), None);
        assert!(status_matches(older, None));
        assert!(status_matches(older, Some("run-b")));
        assert_eq!(
            state(Path::new("/account")),
            Path::new("/account/.local/state/plangraph/feeder")
        );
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
            original.retry_advances(state, Some(Dispatch::Armed), |_| false),
            Ok(false)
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
            .retry_advances(state, phase, |_| false)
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
        assert_eq!(booking.retry_advances(state, phase, |_| false), Ok(false));
    }
}
