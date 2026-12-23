//! Settle each admitted seat in the background of the daemon: save the decision, send it,
//! and keep the marker until the Keeper has answered.
use super::{decision, outbox, Keeper, DECISION, MARKERS};
use crate::checked_run_result::sealed_bytes;
use pg_worker_core::run::{
    record::{run_dir, valid_run_id},
    record_io::atomic_write_private_in_existing_dir,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const DELIVERY: &str = "seat-verdict-delivery.json";
const TICK: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(300);
/// A marker whose run record never appeared is dropped after this age.
const ORPHAN_AGE: Duration = Duration::from_secs(3600);

/// Take one admitted run as far as it can go now; `true` when nothing is left to do.
fn settle(state: &Path, run_id: &str, keeper: &Keeper) -> Result<bool, String> {
    let dir = run_dir(state, run_id).map_err(|_| "bad run id".to_owned())?;
    let Ok(record) = crate::records::read_local_record(state, run_id) else {
        let age = fs::metadata(state.join(MARKERS).join(run_id))
            .and_then(|marker| marker.modified())
            .ok()
            .and_then(|at| at.elapsed().ok());
        return Ok(age.is_some_and(|age| age > ORPHAN_AGE));
    };
    if !crate::runs::terminal(&record) {
        return Ok(false);
    }
    if !record["request"]["verdict_binding"].is_object() {
        return Ok(true);
    }
    let answer = crate::review_artifacts::review_text(state, &record).ok();
    let decision = decision(&record, answer.as_deref());
    let save = |name: &str, value: &Value| {
        atomic_write_private_in_existing_dir(&dir.join(name), value.to_string().as_bytes())
            .map_err(|error| format!("{name} could not be saved: {error}"))
    };
    // Saved before any request and never replaced, so a retry sends the same words.
    match sealed_bytes(&dir.join(DECISION)) {
        Ok(saved) if serde_json::from_slice::<Value>(&saved).ok().as_ref() == Some(&decision) => {}
        Ok(_) => {
            eprintln!("seat verdict of {run_id}: the saved decision differs from the run; held");
            save(DELIVERY, &json!({"result":"held"}))?;
            return Ok(true);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => save(DECISION, &decision)?,
        Err(error) => return Err(format!("the saved decision is not readable: {error}")),
    }
    if !decision["ok"].is_boolean() {
        return Ok(true);
    }
    let directory = dir.to_str().ok_or("run directory is not UTF-8")?;
    let tokens = keeper
        .reviewer_tokens
        .to_str()
        .ok_or("token directory is not UTF-8")?;
    let reply = outbox(
        &["seat-verdict", &keeper.url, directory, tokens],
        Duration::from_secs(60),
    )?;
    if reply["result"] != "ok" {
        eprintln!(
            "seat verdict of {run_id}: the Keeper refused it ({}); it does not count",
            reply["result"].as_str().unwrap_or("unknown")
        );
    }
    save(DELIVERY, &reply)?;
    Ok(true)
}

/// Settle every marked run; a failed delivery waits twice as long before each next try.
fn sweep(state: &Path, keeper: &Keeper, waits: &mut HashMap<String, (Instant, Duration)>) {
    let Ok(markers) = fs::read_dir(state.join(MARKERS)) else {
        return;
    };
    for marker in markers.flatten() {
        let Some(run_id) = marker.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !valid_run_id(&run_id)
            || waits
                .get(&run_id)
                .is_some_and(|(due, _)| *due > Instant::now())
        {
            continue;
        }
        match settle(state, &run_id, keeper) {
            Ok(true) => {
                waits.remove(&run_id);
                match fs::remove_file(marker.path()) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        eprintln!("seat verdict of {run_id}: the marker stays: {error}");
                    }
                    _ => {}
                }
            }
            Ok(false) => {}
            Err(error) => {
                let wait = waits
                    .get(&run_id)
                    .map_or(TICK, |(_, last)| (*last * 2).min(LONGEST_WAIT));
                eprintln!(
                    "seat verdict of {run_id}: {error}; next try in {}s",
                    wait.as_secs()
                );
                waits.insert(run_id, (Instant::now() + wait, wait));
            }
        }
    }
}

/// Deliver in the background of the daemon; a restart continues from the markers.
pub(crate) fn start(state: PathBuf) {
    let Some(keeper) = super::keeper() else {
        return;
    };
    let worker = std::thread::Builder::new().name("seat-verdicts".into());
    let started = worker.spawn(move || {
        let mut waits = HashMap::new();
        loop {
            sweep(&state, &keeper, &mut waits);
            std::thread::sleep(TICK);
        }
    });
    if let Err(error) = started {
        eprintln!("seat verdicts are not delivered: {error}");
    }
}
