//! Bind a booked start to the shared Keeper start budget.

use super::{
    dispatch_attempt, path, request_reservation, reserve_attempt, save, Attempt, Dispatch,
};
use crate::feeder::{live::Setting, Transport};
use pg_worker_core::{
    host_launch::feeder_off,
    run::{
        chain_record::{Admission, Receipt},
        chain_record_pick::{
            booking::{self, Booking, Dispatch as BookingDispatch},
            Item, Pick,
        },
        record::valid_run_id,
        record_file::{read_bytes, ReadError},
    },
};
use std::{path::Path, time::Instant};

/// Reserve and charge a booked start against the exact admitted and observed claim.
/// The native caller holds the explicit-batch lock throughout this operation.
pub fn dispatch(
    keeper: &dyn Transport,
    home: &Path,
    spawner: &Path,
    grant: &Receipt<Admission>,
    live: &Item,
    end: Instant,
) -> Result<(), String> {
    let state = booking::state(home);
    let run = &grant.common.writer_run_id;
    let (booked, phase) =
        Booking::read_attempt(&state, &grant.common.batch_id)?.ok_or("pick_booking_missing")?;
    if phase != Some(BookingDispatch::Entered)
        || booked.run != *run
        || booked.status != booking::status_path(spawner, run)?
    {
        return Err("pick booking changed".into());
    }
    Booking::authorize(&state, &booked.card())?.ok_or("pick_booking_missing")?;
    check_controls(home, booked.pick())?;
    check_claim(&booked, grant, live)?;
    let claims = &grant.detail.epochs;
    let host = &grant.detail.computer;
    let held = match read_attempt(&state, run)? {
        None => reserve_attempt(keeper, &state, host, claims, Some(end), run)?,
        Some(row)
            if row.members == *claims
                && row.dispatch == Dispatch::Unsent
                && row.status.is_none()
                && row.outcome.is_none() =>
        {
            request_reservation(keeper, &state, host, claims, Some(end), run)?
        }
        Some(_) => return Err("start budget dispatch already requested or changed".into()),
    };
    if let Some(row) = held.first() {
        return Err(format!("start budget refused: {}", row["reason"]));
    }
    if let Err(reason) = check_controls(home, booked.pick()) {
        if let Err(error) = settle(keeper, home, run, ("capacity", &reason), end) {
            eprintln!("pick budget for {run}: {error}");
        }
        return Err(reason);
    }
    let status = booked.status.to_str().ok_or("invalid pick status path")?;
    let record = read_attempt(&state, run)?;
    dispatch_attempt(keeper, &state, record, status, Some(end), &mut false)
        .map_err(|error| error.to_string())
}

/// Settle a reservation using the native caller's proven terminal or unreleased outcome.
pub fn settle(
    keeper: &dyn Transport,
    home: &Path,
    run: &str,
    (outcome, reason): (&str, &str),
    end: Instant,
) -> Result<(), String> {
    let state = booking::state(home);
    if let Some(mut record) = read_attempt(&state, run)? {
        if record.outcome.is_none() {
            record.outcome = Some(outcome.into());
            record.reason = super::redacted(reason);
            save(&state, &record)?;
        }
        super::settle(keeper, &state, &record, false, Some(end));
    }
    Ok(())
}

/// Require trial, a clear stop marker, and an unexpired pick at the budget boundary.
pub fn check_controls(home: &Path, pick: &Pick) -> Result<(), String> {
    Setting::require_trial(home)?;
    if feeder_off(home) {
        return Err("kill_switch".into());
    }
    if !(pick.made..pick.valid_until).contains(&chrono::Utc::now().timestamp()) {
        return Err("pick_expired".into());
    }
    Ok(())
}

/// Match the granted epoch and revision to the current observation of the booked item.
fn check_claim(booked: &Booking, grant: &Receipt<Admission>, live: &Item) -> Result<(), String> {
    let [item] = booked.pick().items.as_slice() else {
        return Err("invalid pick roster".into());
    };
    let [admitted] = grant.common.items.as_slice() else {
        return Err("invalid pick claim roster".into());
    };
    if grant.common.state != "admitted"
        || admitted.key != item.key
        || live.key != item.key
        || grant.detail.epochs.len() != 1
        || grant
            .detail
            .launch_claimed
            .as_ref()
            .is_none_or(|keys| keys.len() != 1 || !keys.contains(&item.key))
    {
        return Err("invalid pick claim roster".into());
    }
    let epoch = booked.epoch.checked_add(1).ok_or("item_epoch_changed")?;
    if grant.detail.epochs.get(&item.key) != Some(&epoch) || live.epoch != epoch {
        return Err("item_epoch_changed".into());
    }
    if admitted.revision.trim().is_empty() || live.revision != admitted.revision {
        return Err("item_revision_changed".into());
    }
    Ok(())
}

/// Open the exact named attempt and hold unreadable evidence in place.
fn read_attempt(state: &Path, run: &str) -> Result<Option<Attempt>, String> {
    if !valid_run_id(run) {
        return Err("invalid pick run id".into());
    }
    match read_bytes(&path(state, run)) {
        Ok(bytes) => {
            let record: Attempt =
                serde_json::from_slice(&bytes).map_err(|_| "invalid pick start reservation")?;
            if record.attempt != run {
                return Err("invalid pick start reservation".into());
            }
            Ok(Some(record))
        }
        Err(ReadError::Missing) => Ok(None),
        Err(ReadError::Invalid) => Err("unreadable pick start reservation".into()),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
