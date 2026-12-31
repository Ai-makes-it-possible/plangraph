//! Dispatch phases and recovery under the native explicit-batch lock.

use super::Booking;
use crate::{
    lockfile::{self, LockGuard},
    run::{
        chain_record::{self, Admission, Landing, LandingQueue},
        record::{run_dir, valid_run_id},
        record_file::{read_bytes, read_json, ReadError},
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

/// Native entry is the point after which absence of a receipt cannot authorize retry.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dispatch {
    Prepared,
    Armed,
    Entered,
    Unanswered,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DispatchBooking<B> {
    booking: B,
    dispatch: Dispatch,
}

impl Booking {
    /// Read the current booking and phase. Older bookings have no phase.
    pub fn read_attempt(
        state: &Path,
        id: &str,
    ) -> Result<Option<(Self, Option<Dispatch>)>, String> {
        let file = match read_bytes(&Self::path(state, id)?) {
            Ok(bytes) => bytes,
            Err(ReadError::Missing) => return Ok(None),
            Err(ReadError::Invalid) => return Err("pick_booking_unreadable".into()),
        };
        let (mut row, dispatch) = match serde_json::from_slice::<DispatchBooking<Self>>(&file) {
            Ok(saved) => (saved.booking, Some(saved.dispatch)),
            Err(_) => (
                serde_json::from_slice(&file).map_err(|_| "pick_booking_invalid")?,
                None,
            ),
        };
        row.sealed = row.sealed.open()?;
        if dispatch.is_some_and(|phase| (phase == Dispatch::Prepared) != row.unsent)
            || row.sealed.pick.as_ref().is_none_or(|pick| pick.id != id)
            || row.pins.len() != row.pick().items.len()
            || !valid_run_id(&row.run)
            || !row
                .status
                .ends_with(format!("status-pick-{}/status.txt", row.run))
        {
            return Err("pick_booking_invalid".into());
        }
        Ok(Some((row, dispatch)))
    }

    /// Publish a phase with the batch lock held. Older readers reject the phase envelope.
    pub fn save_dispatch(&mut self, state: &Path, dispatch: Dispatch) -> Result<(), String> {
        self.unsent = dispatch == Dispatch::Prepared;
        let bytes = serde_json::to_vec(&DispatchBooking {
            booking: &*self,
            dispatch,
        })
        .map_err(|_| "pick_booking_invalid")?;
        atomic_write_private(&Self::path(state, &self.pick().id)?, &bytes)
            .map_err(|_| "pick_booking_unwritable")?;
        sync_dir(state)
    }

    /// Fence a duplicate claim after native replay, with the same batch lock held.
    pub fn enter_registration(state: &Path, card: &Value) -> Result<(), String> {
        let Some(booked) = Self::authorize(state, card)? else {
            return Ok(());
        };
        let (mut current, dispatch) =
            Self::read_attempt(state, &booked.pick().id)?.ok_or("pick_booking_missing")?;
        if current.run != booked.run {
            return Err("pick booking changed".into());
        }
        match dispatch {
            None => Ok(()),
            Some(Dispatch::Armed | Dispatch::Unanswered) => {
                current.save_dispatch(state, Dispatch::Entered)
            }
            Some(Dispatch::Prepared | Dispatch::Entered) => {
                Err("pick registration outcome is unresolved".into())
            }
        }
    }

    /// Take an entered attempt back to armed when its registration failed before any claim
    /// existed: no admission, no pending claim request and no saved native request.
    pub fn abort_registration(&self, state: &Path, spawner: &Path) -> Result<(), String> {
        let (mut current, dispatch) =
            Self::read_attempt(state, &self.pick().id)?.ok_or("pick_booking_missing")?;
        if current.run != self.run {
            return Err("pick booking changed".into());
        }
        if dispatch != Some(Dispatch::Entered) {
            return Ok(());
        }
        let directory = run_dir(spawner, &self.run).map_err(|error| error.to_string())?;
        if !matches!(
            chain_record::read::<Admission>(spawner, &self.run),
            Ok(None)
        ) || !missing(&directory.join("pending-batch-claim.json"))
            || !missing(&directory.join("native-request.json"))
        {
            return Err("pick claim evidence exists; registration stays entered".into());
        }
        current.save_dispatch(state, Dispatch::Armed)
    }

    /// Anchor prior booking evidence before authorizing dispatch.
    pub fn mark_history(state: &Path, id: &str) -> Result<(), String> {
        let path = history_path(state, id)?;
        ensure_private_dir(&path).map_err(|_| "pick_booking_history_unwritable")?;
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            return Err("pick_booking_history_unreadable".into());
        }
        sync_dir(state)
    }

    /// Check for prior authorization before treating a missing booking as a first attempt.
    pub fn has_history(state: &Path, id: &str) -> Result<bool, String> {
        Ok(!missing(&history_path(state, id)?))
    }

    /// Preserve the exact active record before replacing it with the batch lock held.
    pub fn archive(&self, state: &Path) -> Result<(), String> {
        let id = &self.pick().id;
        Self::mark_history(state, id)?;
        let bytes = read_bytes(&Self::path(state, id)?).map_err(|_| "pick_booking_unreadable")?;
        let history = history_path(state, id)?;
        let path = history.join(format!("{}-{:x}.json", self.run, Sha256::digest(&bytes)));
        match read_bytes(&path) {
            Ok(saved) if saved == bytes => (),
            Err(ReadError::Missing) => {
                atomic_write_private(&path, &bytes)
                    .map_err(|_| "pick_booking_history_unwritable")?;
            }
            _ => return Err("pick_booking_history_unreadable".into()),
        }
        sync_dir(&history)
    }

    /// Read the retry epoch under the batch lock from dispatch and claim evidence.
    pub fn retry_advances(
        &self,
        spawner: &Path,
        dispatch: Option<Dispatch>,
        proven_end: impl FnOnce(&Value) -> bool,
    ) -> Result<bool, String> {
        let run = &self.run;
        let held = |reason| format!("pick already booked for {run}: {reason}");
        let directory = run_dir(spawner, run).map_err(|_| held("invalid run id"))?;
        let owner_missing = match read_json(&directory.join("record.json")) {
            Ok(row) if self.matches(&row) && proven_end(&row) => false,
            Ok(_) => return Err(held("owner has no matching terminal receipt")),
            Err(ReadError::Missing) => true,
            Err(ReadError::Invalid) => return Err(held("owner record is unreadable")),
        };
        if !matches!(chain_record::read::<Landing>(spawner, run), Ok(None))
            || !matches!(chain_record::read::<LandingQueue>(spawner, run), Ok(None))
        {
            return Err(held("landing evidence exists or is unreadable"));
        }
        if !missing(&directory.join("pending-batch-claim.json")) {
            return Err(held("claim request is pending or unreadable"));
        }
        if owner_missing && !missing(&directory.join("batch-handoff.json")) {
            return Err(held("handoff exists without a terminal owner record"));
        }
        let items = &self.pick().items;
        if items.is_empty() || self.pins.len() != items.len() {
            return Err(held("invalid roster"));
        }
        match chain_record::read::<Admission>(spawner, run) {
            Ok(Some(receipt))
                if receipt.common.state == "released"
                    && receipt.common.batch_id == self.pick().id
                    && receipt.detail.epochs.len() == items.len() =>
            {
                let advanced = items.iter().zip(&self.pins).all(|(item, pin)| {
                    receipt
                        .detail
                        .epochs
                        .get(&item.key)
                        .is_some_and(|epoch| pin.epoch.checked_add(1) == Some(*epoch))
                });
                if advanced {
                    Ok(true)
                } else {
                    Err(held("returned claim has the wrong epoch"))
                }
            }
            Ok(None)
                if (matches!(dispatch, Some(Dispatch::Prepared | Dispatch::Armed))
                    || (dispatch.is_none() && self.unsent))
                    && owner_missing
                    && missing(&directory.join("native-request.json")) =>
            {
                Ok(false)
            }
            Ok(None) => Err(held("dispatch outcome is unknown")),
            _ => Err(held("claim return is unconfirmed")),
        }
    }

    /// Read the original running owner after its supervisor release is acknowledged.
    pub fn released_owner(&self, spawner: &Path) -> Result<Option<Value>, String> {
        let directory = run_dir(spawner, &self.run).map_err(|error| error.to_string())?;
        let row = match read_json(&directory.join("record.json")) {
            Ok(row) if self.matches(&row) && row["status"] == "running" => row,
            Ok(_) | Err(ReadError::Missing) => return Ok(None),
            Err(ReadError::Invalid) => return Err("pick owner record is unreadable".into()),
        };
        Ok(read_json(&directory.join("batch-handoff.json"))
            .is_ok_and(|ack| ack == true)
            .then_some(row))
    }
}

/// Use the same explicit-batch anchor as native registration and claim maintenance.
/// The feeder takes its own lock first and drops this lock before spawning.
pub fn lock_batch(spawner: &Path, id: &str) -> Result<LockGuard, String> {
    if !valid_run_id(id) {
        return Err("invalid pick id".into());
    }
    let directory = spawner.join("run-lifecycle/batch-admission-locks");
    ensure_private_dir(&directory).map_err(|error| error.to_string())?;
    let path = directory.join(format!("{:x}.lock", Sha256::digest(id.as_bytes())));
    lockfile::lock_for(&path, Duration::ZERO)
        .map_err(|error| format!("pick {id} batch admission lock: {error}"))
}

/// Locate the archived records of this pick.
fn history_path(state: &Path, id: &str) -> Result<PathBuf, String> {
    Ok(Booking::path(state, id)?.with_extension("history"))
}

/// Persist the directory entry for a new phase or history anchor.
fn sync_dir(path: &Path) -> Result<(), String> {
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())
}

/// Treat only a definitive missing entry as absence of evidence.
fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}
