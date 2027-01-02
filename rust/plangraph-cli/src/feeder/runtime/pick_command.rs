//! Start the explicitly named feeder selection through native batch registration.

use super::*;
use crate::feeder::picks::{checks, store};
use pg_worker_core::{
    host_command::capture_until,
    redact::redact,
    run::{
        chain_record::{self, Admission, Landing, LandingQueue, Receipt},
        chain_record_pick::{
            booking::{self, Booking},
            Item, Pick,
        },
        record::{new_run_id, run_dir},
        record_file::{read_json, ReadError},
        record_io::atomic_write_private,
    },
};
use std::process::Stdio;

#[cfg(test)]
mod tests;

/// The explicit command is reached only by the public hand invocation.
pub(super) fn run(home: &Path, env: &Env, id: &str, paths: &[String]) -> i32 {
    let result = (|| {
        if !cfg!(target_os = "linux") {
            return Err("trial pick requires Linux".into());
        }
        let mut args = vec!["--once".into(), "--dry-run".into(), "--live-facts".into()];
        for pair in paths.chunks(2) {
            if pair.len() != 2
                || !matches!(pair[0].as_str(), "--repo" | "--policy" | "--house-rules")
            {
                return Err("usage: plangraph feed start-pick ID [--repo PATH] [--policy PATH] [--house-rules PATH]".into());
            }
            args.extend_from_slice(pair);
        }
        let mut options = command::options(home, &args)?;
        options.started = Some(Instant::now());
        let state = booking::state(home);
        let spawner = places::spawner_state(env, home);
        start(
            home,
            &state,
            &spawner,
            id,
            |pick| reads::manual(home, env, &options, &state, pick),
            |booked| launch(home, &claim_env(env), &state, booked),
        )
    })();
    let row = match result {
        Ok(run) => json!({"decision":"started_pick", "pick_id":id, "run":run}),
        Err(reason) => json!({"decision":"refused", "pick_id":id, "reason":reason, "error":true}),
    };
    println!("{row}");
    state::exit_code(&row)
}

/// Admit a fresh attempt only after the previous owner has failed and released its claim.
fn retry_epoch(spawner: &Path, previous: &Booking) -> Result<u64, String> {
    let run = &previous.run;
    let held = || format!("pick already booked for {run}");
    let directory = run_dir(spawner, run).map_err(|_| held())?;
    let row = match read_json(&directory.join("record.json")) {
        Ok(row) => row,
        Err(ReadError::Missing) if previous.refused => return Ok(previous.epoch),
        _ => return Err(held()),
    };
    if !previous.matches(&row)
        || !matches!(row["status"].as_str(), Some("failed" | "refused"))
        || !receipts::proven_end(&row)
        || !matches!(chain_record::read::<Landing>(spawner, run), Ok(None))
        || !matches!(chain_record::read::<LandingQueue>(spawner, run), Ok(None))
    {
        return Err(held());
    }
    let [item] = previous.pick().items.as_slice() else {
        return Err(held());
    };
    match chain_record::read::<Admission>(spawner, run) {
        Ok(Some(receipt))
            if receipt.common.state == "released"
                && receipt.common.batch_id == previous.pick().id =>
        {
            receipt
                .detail
                .epochs
                .get(&item.key)
                .copied()
                .filter(|epoch| previous.epoch.checked_add(1) == Some(*epoch))
                .ok_or_else(held)
        }
        Ok(None) if previous.refused => Ok(previous.epoch),
        _ => Err(held()),
    }
}

/// Save the immutable booking before making the spawner call.
fn start(
    home: &Path,
    state: &Path,
    spawner: &Path,
    id: &str,
    compare: impl FnOnce(&Pick) -> Result<checks::Rebuilt, String>,
    runner: impl FnOnce(&Booking) -> Result<Value, String>,
) -> Result<Value, String> {
    live::Setting::require_trial(home)?;
    if !state.is_dir() {
        return Err("pick_not_stored".into());
    }
    let _lock = state::lock(state).map_err(|error| {
        Booking::read(state, id)
            .ok()
            .flatten()
            .map_or(error, |row| format!("pick already booked for {}", row.run))
    })?;
    let previous = Booking::read(state, id)?;
    let retry = previous
        .as_ref()
        .map(|row| retry_epoch(spawner, row))
        .transpose()?;
    let prior_pins = previous
        .as_ref()
        .map(|row| (row.epoch, row.revision.clone(), row.definition.clone()));
    let original = match previous {
        Some(previous) => Some(previous.sealed),
        None => store::read(state)?,
    };
    let sealed = original
        .filter(|saved| saved.pick.as_ref().is_some_and(|pick| pick.id == id))
        .ok_or("pick_not_stored")?;
    let pick = sealed.pick.as_ref().expect("named sealed pick");
    checks::controls(home, pick)?;
    let checks::Rebuilt { item, definition } = compare(pick).map_err(|reason| redact(&reason))?;
    let [selected] = pick.items.as_slice() else {
        return Err("invalid pick roster".into());
    };
    if item.key != selected.key || (retry.is_none() && item.revision != selected.revision) {
        return Err("item_revision_changed".into());
    }
    if item.epoch != retry.unwrap_or(selected.epoch) {
        return Err("item_epoch_changed".into());
    }
    if let Some((epoch, revision, pin)) = prior_pins {
        if definition != pin || (item.epoch == epoch && item.revision != revision) {
            return Err("item_revision_changed".into());
        }
    }
    checks::controls(home, pick)?;
    let run = new_run_id();
    let status = booking::status_path(spawner, &run)?;
    let Item {
        epoch, revision, ..
    } = item;
    let mut booked = Booking {
        sealed,
        run,
        status,
        epoch,
        revision,
        definition,
        refused: false,
    };
    let write = |row: &Booking| -> Result<(), String> {
        atomic_write_private(
            &Booking::path(state, id)?,
            &serde_json::to_vec(row).map_err(|_| "pick_booking_invalid")?,
        )
        .map_err(|_| "pick_booking_unwritable".into())
    };
    start_record::append(state, journal(&booked, "start"))?;
    write(&booked)?;
    let row = runner(&booked)?;
    let matches = booked.matches(&row);
    if matches && receipts::admitted(&row) && row["base_admitted"] == true {
        start_record::append(state, journal(&booked, "result"))?;
        return Ok(row);
    }
    if matches && receipts::proven_end(&row) || row["status"] == "refused" {
        booked.refused = true;
        write(&booked)?;
        if matches {
            start_record::append(state, journal(&booked, "result"))?;
        }
        return Err(redact(
            row["reason"]
                .as_str()
                .or_else(|| row["error"].as_str())
                .unwrap_or("pick_start_refused"),
        ));
    }
    Err("pick_receipt_mismatch".into())
}

/// Return the ledger row that identifies this attempt independently of its reply.
fn journal(booked: &Booking, event: &str) -> Value {
    json!({"event":event, "at":chrono::Utc::now().timestamp(),
        "pick_id":booked.pick().id, "run_id":booked.run, "status_path":booked.status,
        "items":booked.pick().card["item_keys"], "estimate_tokens":booked.pick().card["estimate_tokens"]})
}

/// Use the existing native spawn adapter with the exact card and brief from the booking.
fn launch(home: &Path, env: &Env, state: &Path, booked: &Booking) -> Result<Value, String> {
    let pick = booked.pick();
    let repo = pick.card["repo"].as_str().ok_or("card.repo missing")?;
    let dir = tempfile::Builder::new()
        .prefix("pick-launch-")
        .tempdir_in(state)
        .map_err(|_| "cannot create pick launch directory")?;
    let mut command = adapters::spawn_command(
        env,
        Path::new(repo),
        dir.path(),
        &booked.card(),
        &pick.brief,
    )
    .map_err(|error| redact(&error.to_string()))?;
    checks::controls(home, pick)?;
    // Keep the caller alive through the spawner's 180-second admission and rollback window.
    let end = Instant::now() + Duration::from_secs(200);
    capture_until(
        command.stdin(Stdio::null()),
        Some((end, end)),
        &mut false,
        true,
        |output| serde_json::from_slice(&output.stdout).map_err(std::io::Error::other),
    )
    .map_err(|_| format!("pick_launch_outcome_unknown: {}", booked.run))
}

/// Read the active booking when the placed native registration asks to claim or release.
pub(in crate::feeder) fn check_owner(env: &Env, args: &[String]) -> Result<(), String> {
    let [id, run, state, phase, seconds] = args else {
        return Err("invalid pick check arguments".into());
    };
    let home = Path::new(env.get("HOME").ok_or("pick_booking_missing")?);
    let state = Path::new(state);
    let seconds = seconds
        .parse::<u64>()
        .ok()
        .filter(|value| (1..=30).contains(value))
        .ok_or("invalid pick check cutoff")?;
    let end = Instant::now() + Duration::from_secs(seconds);
    let booked = Booking::read(&booking::state(home), id)?.ok_or("pick_booking_missing")?;
    if booked.refused || booked.run != *run || booked.status != booking::status_path(state, run)? {
        return Err("pick booking changed".into());
    }
    booked.check_journal(&booking::state(home))?;
    let admission: Option<Receipt<Admission>> = match phase.as_str() {
        "claim" => None,
        "release" => Some(
            chain_record::read::<Admission>(state, run)
                .map_err(|error| error.to_string())?
                .filter(|receipt| {
                    receipt.common.batch_id == *id && receipt.common.state == "admitted"
                })
                .ok_or("pick claim admission missing")?,
        ),
        _ => return Err("invalid pick check phase".into()),
    };
    checks::owner_check(home, env, &booked, admission.as_ref(), end)
}
