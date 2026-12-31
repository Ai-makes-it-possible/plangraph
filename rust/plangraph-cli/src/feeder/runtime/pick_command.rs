//! Start the explicitly named feeder selection through native batch registration.

use super::*;
use crate::feeder::picks::{checks, store};
use pg_worker_core::{
    host_command::capture_until,
    redact::redact,
    run::{
        chain_record::{self, Admission, Receipt},
        chain_record_pick::{
            booking::{self, Booking, Dispatch, Pin},
            Pick,
        },
        record::new_run_id,
    },
};
use std::process::Stdio;

mod given;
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
            |booked, outcome, reason| {
                let keeper = adapters::Keeper { env };
                let end = Instant::now() + Duration::from_secs(10);
                if let Err(error) =
                    pick_start_budget::settle(&keeper, home, &booked.run, (outcome, reason), end)
                {
                    eprintln!("pick budget for {}: {error}", booked.run);
                }
            },
        )
    })();
    let row = match result {
        Ok(run) => json!({"decision":"started_pick", "pick_id":id, "run":run}),
        Err(reason) => json!({"decision":"refused", "pick_id":id, "reason":reason, "error":true}),
    };
    println!("{row}");
    state::exit_code(&row)
}

/// Save the immutable booking before making the spawner call.
/// The booking passes through the dispatch phases under the explicit-batch lock that native
/// registration takes, so a retry never overlaps an attempt that may still enter.
fn start(
    home: &Path,
    state: &Path,
    spawner: &Path,
    id: &str,
    compare: impl FnOnce(&Pick) -> Result<checks::Rebuilt, String>,
    runner: impl FnOnce(&Booking) -> Result<Value, String>,
    settle: impl Fn(&Booking, &str, &str),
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
    let batch = booking::lock_batch(spawner, id)?;
    let previous = Booking::read_attempt(state, id)?;
    if previous.is_none() && Booking::has_history(state, id)? {
        return Err("pick_booking_missing".into());
    }
    let died = previous
        .as_ref()
        .is_some_and(|(_, phase)| matches!(phase, Some(Dispatch::Prepared | Dispatch::Armed)));
    let retry = previous
        .as_ref()
        .map(|(row, phase)| row.retry_advances(spawner, *phase, receipts::proven_end))
        .transpose()?;
    let prior_pins = previous.as_ref().map(|(row, _)| row.pins.clone());
    let original = match previous {
        Some((previous, _)) => {
            previous.archive(state)?;
            if died {
                given::withdraw(spawner, &previous, given::DIED);
            }
            Some(previous.sealed)
        }
        None => store::read(state)?,
    };
    let sealed = original
        .filter(|saved| saved.pick.as_ref().is_some_and(|pick| pick.id == id))
        .ok_or("pick_not_stored")?;
    let pick = sealed.pick.as_ref().expect("named sealed pick");
    checks::controls(home, pick)?;
    let checks::Rebuilt { items, definitions } = compare(pick).map_err(|reason| redact(&reason))?;
    if items.is_empty() || items.len() != pick.items.len() || definitions.len() != items.len() {
        return Err("invalid pick roster".into());
    }
    for (index, (item, selected)) in items.iter().zip(&pick.items).enumerate() {
        if item.key != selected.key || (retry.is_none() && item.revision != selected.revision) {
            return Err("item_revision_changed".into());
        }
        // A returned claim moved every member's epoch by one; a retry otherwise keeps the booked one.
        let expected = match (retry, &prior_pins) {
            (Some(advanced), Some(pins)) => pins[index].epoch + u64::from(advanced),
            _ => selected.epoch,
        };
        if item.epoch != expected {
            return Err("item_epoch_changed".into());
        }
        if let Some(pins) = &prior_pins {
            let pin = &pins[index];
            if definitions[index] != pin.definition
                || (item.epoch == pin.epoch && item.revision != pin.revision)
            {
                return Err("item_revision_changed".into());
            }
        }
    }
    checks::controls(home, pick)?;
    let run = new_run_id();
    let status = booking::status_path(spawner, &run)?;
    let pins = items
        .into_iter()
        .zip(definitions)
        .map(|(item, definition)| Pin {
            epoch: item.epoch,
            revision: item.revision,
            definition,
        })
        .collect();
    let mut booked = Booking {
        sealed,
        run,
        status,
        pins,
        refused: false,
        unsent: true,
    };
    Booking::mark_history(state, id)?;
    start_record::append(state, journal(&booked, "start"))?;
    booked.save_dispatch(state, Dispatch::Prepared)?;
    given::publish(spawner, &booked)?;
    booked.save_dispatch(state, Dispatch::Armed)?;
    drop(batch);
    let row = match runner(&booked) {
        Ok(row) => row,
        Err(reason) => {
            if reason.starts_with("pick_launch_outcome_unknown") {
                note_unanswered(spawner, state, &booked);
            }
            return Err(reason);
        }
    };
    let matches = booked.matches(&row);
    if matches && receipts::admitted(&row) && row["base_admitted"] == true {
        start_record::append(state, journal(&booked, "result"))?;
        return Ok(row);
    }
    if matches && receipts::proven_end(&row) || row["status"] == "refused" {
        booked.refused = true;
        keep_phase(spawner, state, &mut booked)?;
        if matches {
            start_record::append(state, journal(&booked, "result"))?;
        }
        let reason = redact(
            row["reason"]
                .as_str()
                .or_else(|| row["error"].as_str())
                .unwrap_or("pick_start_refused"),
        );
        // A refusal never ran the writer; only a proven end of a started run charges the budget.
        let refused = row["status"] == "refused";
        if refused {
            given::withdraw(spawner, &booked, &reason);
        }
        settle(
            &booked,
            if refused { "capacity" } else { "failure" },
            &reason,
        );
        return Err(reason);
    }
    Err("pick_receipt_mismatch".into())
}

/// Rewrite the booking with the phase that native registration left, under the batch lock.
fn keep_phase(spawner: &Path, state: &Path, booked: &mut Booking) -> Result<(), String> {
    let id = booked.pick().id.clone();
    let _batch = booking::lock_batch(spawner, &id)?;
    let (current, phase) = Booking::read_attempt(state, &id)?.ok_or("pick_booking_missing")?;
    if current.run != booked.run {
        return Err("pick booking changed".into());
    }
    booked.save_dispatch(state, phase.unwrap_or(Dispatch::Armed))
}

/// Remember that the spawner may have received the launch although its answer was lost.
fn note_unanswered(spawner: &Path, state: &Path, booked: &Booking) {
    let id = &booked.pick().id;
    let Ok(_batch) = booking::lock_batch(spawner, id) else {
        return;
    };
    if let Ok(Some((mut current, Some(Dispatch::Armed)))) = Booking::read_attempt(state, id) {
        if current.run == booked.run {
            if let Err(error) = current.save_dispatch(state, Dispatch::Unanswered) {
                eprintln!("pick {id}: {error}");
            }
        }
    }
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
        &booked.brief(),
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

/// Read the active booking when the placed native registration asks to claim, release or settle.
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
    let kept = booking::state(home);
    let booked = Booking::read(&kept, id)?.ok_or("pick_booking_missing")?;
    if booked.refused || booked.run != *run || booked.status != booking::status_path(state, run)? {
        return Err("pick booking changed".into());
    }
    booked.check_journal(&kept)?;
    let keeper = adapters::Keeper { env };
    match phase.as_str() {
        "claim" => {
            checks::owner_check(home, env, &booked, None, end)?;
            Booking::enter_registration(&kept, &booked.card())
        }
        "release" => {
            let admission = chain_record::read::<Admission>(state, run)
                .map_err(|error| error.to_string())?
                .filter(|receipt: &Receipt<Admission>| {
                    receipt.common.batch_id == *id && receipt.common.state == "admitted"
                })
                .ok_or("pick claim admission missing")?;
            let live = checks::owner_check(home, env, &booked, Some(&admission), end)?;
            pick_start_budget::dispatch(&keeper, home, state, &admission, &live, end)
        }
        "settle" => pick_start_budget::settle(
            &keeper,
            home,
            run,
            ("capacity", "native start did not complete"),
            end,
        ),
        _ => Err("invalid pick check phase".into()),
    }
}
