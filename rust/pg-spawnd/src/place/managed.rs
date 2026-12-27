//! Admission for the compatibility seat launcher, using the shared live chooser.
use super::live::print_json;
use owner::{direct_child, owner, owner_at, owner_gone, Owner};
use policy::{checkout_head, choose, placement, refusal, Request};
use receipts::{launched, local_non_start, origin_run, recover_remote, run_receipts, terminal};

mod owner;
mod policy;
mod receipts;
pub(super) mod target;
use pg_worker_core::{
    admission::{ledger, live},
    lockfile,
    run::{
        record::valid_run_id,
        record_file::{read_json, ReadError, MAX_RECORD_BYTES},
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize, Serialize)]
struct Pending {
    owner: Owner,
    dispatched: bool,
    local: bool,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    checkout_head: Option<String>,
    #[serde(default)]
    attempt: Option<String>,
}

/// Accept the seat adapter's candidate restrictions and keep card data off argv.
pub(super) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let input = io::stdin().lock().take(MAX_RECORD_BYTES + 1);
    match args {
        [state, operation, pid, registry] if operation == "admit" => {
            let request: Request =
                serde_json::from_reader(input).map_err(|_| "invalid managed placement request")?;
            let home = std::env::home_dir().ok_or("missing home for placement profile lookup")?;
            let registry_path = Path::new(registry);
            let registry = match live::registry_at(registry_path, &home) {
                Ok(registry) => registry,
                Err(error) => return print_json(out, &refusal(&request, &error)),
            };
            print_json(
                out,
                &admit(Path::new(state), request, &registry, registry_path, pid)?,
            )
        }
        [state, operation, pid, id, attempt] if valid_run_id(id) && valid_run_id(attempt) => {
            update(Path::new(state), id, attempt, owner(pid)?, operation)
        }
        _ => Err("invalid managed placement arguments".into()),
    }
}

/// Reserve once for a card on this origin. Receipt replay never gets a second start.
fn admit(
    state: &Path,
    request: Request,
    registry: &pg_worker_core::hosts::HostRegistry,
    registry_path: &Path,
    pid: &str,
) -> Result<Value, String> {
    let choose = |id| choose(state, &request, registry, registry_path, id);
    if request.preview {
        let mut result = placement(choose(None)?, None, None);
        if let Some(attempt) = request.dispatch_attempt.filter(|id| valid_run_id(id)) {
            result["dispatch_attempt"] = json!(attempt);
        }
        return Ok(result);
    }
    let owner = owner(pid)?;
    let checkout = request
        .key
        .get(3)
        .and_then(Value::as_str)
        .map(Path::new)
        .or(request.checkout.as_deref());
    let head = checkout.and_then(checkout_head);
    // Keep one ownership lock across checkout changes, while replay requires the same basis.
    let id = format!("run-{}", pg_spawnd::pyjson::card_hash(&request.key));
    let path = managed_path(state, &id);
    ensure_private_dir(path.parent().expect("managed receipt directory"))
        .map_err(|e| e.to_string())?;
    let _lock = lock_receipt(&path)?;
    let mut retrying_local_start = false;
    match read_json(&path) {
        Ok(prior) => {
            let same_basis = prior["checkout_head"].as_str() == head.as_deref();
            let different_basis =
                || refusal(&request, "another checkout head holds dispatch ownership");
            if let Some(mut record) = origin_run(state, &id, &prior) {
                if terminal(&record) {
                    release(state, &id, &path)?;
                } else if let Some(answer) = recover_remote(registry, &id, &prior, &record) {
                    if let Some(receipt) = answer {
                        return Ok(if same_basis {
                            receipt
                        } else {
                            different_basis()
                        });
                    }
                    release(state, &id, &path)?;
                } else if !same_basis {
                    return Ok(different_basis());
                } else {
                    record["_placement_replay"] = json!(true);
                    return Ok(json!({"receipt": record}));
                }
            } else if let Ok(pending) = serde_json::from_value::<Pending>(prior.clone()) {
                let continuing = pending.owner == owner
                    && pending.attempt.is_some()
                    && request.previous == pending.attempt;
                let owner_dead = owner_gone(pending.owner);
                // A caller reenters local admission only after native startup refuses a writer slot.
                retrying_local_start = continuing && pending.local && pending.dispatched;
                let recoverable = if !pending.dispatched {
                    continuing || owner_dead
                } else if pending.local {
                    retrying_local_start || owner_dead && local_non_start(state, &id, &pending)
                } else if continuing || owner_dead {
                    match recover_remote(registry, &id, &prior, &Value::Null) {
                        Some(Some(receipt)) => {
                            return Ok(if same_basis {
                                receipt
                            } else {
                                different_basis()
                            })
                        }
                        Some(None) => true,
                        None => false,
                    }
                } else {
                    false
                };
                if !recoverable {
                    return Ok(refusal(
                        &request,
                        "an identical card already holds dispatch ownership",
                    ));
                }
                release(state, &id, &path)?;
            } else {
                return Ok(refusal(&request, "the saved placement run is unavailable"));
            }
        }
        Err(ReadError::Missing) => {}
        Err(ReadError::Invalid) => return Err("unreadable managed placement receipt".into()),
    }
    let mut pending = Pending {
        owner,
        dispatched: false,
        local: false,
        target: None,
        checkout_head: head,
        attempt: Some(pg_worker_core::run::record::new_run_id()),
    };
    write_receipt(&path, &pending)?;
    let choice = match choose(Some(&id)) {
        Ok(choice) => choice,
        Err(error) => {
            release(state, &id, &path)?;
            return Ok(refusal(&request, &error));
        }
    };
    if choice.host.is_none() {
        release(state, &id, &path)?;
        return Ok(placement(choice, None, None));
    }
    pending.local = choice.host == request.local;
    pending.target.clone_from(&choice.host);
    pending.dispatched = pending.local && retrying_local_start;
    if let Err(error) = write_receipt(&path, &pending) {
        release(state, &id, &path)?;
        return Err(error);
    }
    Ok(placement(choice, Some(&id), pending.attempt.as_deref()))
}

/// Advance the current owner's dispatch state or settle its durable receipt.
fn update(
    state: &Path,
    id: &str,
    attempt: &str,
    owner: Owner,
    operation: &str,
) -> Result<(), String> {
    let path = managed_path(state, id);
    let _lock = lock_receipt(&path)?;
    let prior = match read_json(&path) {
        Ok(receipt) => receipt,
        Err(ReadError::Missing) if operation == "settle" => return Ok(()),
        Err(ReadError::Missing) => return Err("missing dispatch ownership".into()),
        Err(ReadError::Invalid) => return Err("unreadable managed placement receipt".into()),
    };
    if prior["run_id"].is_string() && operation == "settle" {
        return Ok(());
    }
    let mut pending: Pending =
        serde_json::from_value(prior.clone()).map_err(|_| "invalid dispatch ownership")?;
    if pending.attempt.as_deref() != Some(attempt) {
        return if operation == "settle" {
            Ok(())
        } else {
            Err("dispatch attempt changed".into())
        };
    }
    if pending.owner != owner {
        if operation == "arm"
            && pending.local
            && pending.dispatched
            && direct_child(pending.owner, owner)
        {
            pending.owner = owner;
            return write_receipt(&path, &pending);
        }
        return if operation == "settle" {
            Ok(())
        } else {
            Err("dispatch ownership changed".into())
        };
    }
    match operation {
        "arm" if !pending.dispatched => {
            pending.dispatched = true;
            write_receipt(&path, &pending)
        }
        "settle"
            if !pending.dispatched
                || origin_run(state, id, &prior).is_some_and(|run| terminal(&run))
                || pending.local
                    && run_receipts(state, id, pending.attempt.as_deref())
                        .any(|run| !launched(&run) && terminal(&run)) =>
        {
            release(state, id, &path)
        }
        // The child may still be publishing its PID. Admission rechecks durable evidence.
        "settle" => Ok(()),
        _ => Err("invalid dispatch state transition".into()),
    }
}

fn managed_path(state: &Path, id: &str) -> PathBuf {
    state.join("placement/managed").join(format!("{id}.json"))
}

fn lock_receipt(path: &Path) -> Result<lockfile::LockGuard, String> {
    lockfile::lock_private(&path.with_extension("lock"), Duration::from_secs(2))
        .map_err(|e| e.to_string())
}

/// Hold the active placement until the native drive reservation publishes the writer PID.
pub(crate) fn native_start_guard(
    state: &Path,
    record: &Value,
) -> Result<Option<lockfile::LockGuard>, String> {
    let Some(id) = record["placement"]["reservation_id"].as_str() else {
        return Ok(None);
    };
    if !valid_run_id(id) {
        return Err("invalid managed reservation ID".into());
    }
    let path = managed_path(state, id);
    let lock = lock_receipt(&path)?;
    let pending: Pending = read_json(&path)
        .ok()
        .and_then(|saved| serde_json::from_value(saved).ok())
        .ok_or("missing managed native dispatch ownership")?;
    let child = owner_at(std::process::id())?;
    if !pending.local
        || !pending.dispatched
        || record["placement"]["reservation_attempt"].as_str() != pending.attempt.as_deref()
        || !direct_child(pending.owner, child)
        || run_receipts(state, id, pending.attempt.as_deref()).any(|receipt| launched(&receipt))
    {
        return Err("managed native dispatch ownership changed".into());
    }
    Ok(Some(lock))
}

/// Persist dispatch ownership and its transitions before the caller continues.
fn write_receipt(path: &Path, receipt: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec(receipt).map_err(|e| e.to_string())?;
    atomic_write_private(path, &bytes).map_err(|e| e.to_string())
}

/// Return the host's capacity before making the card available for another dispatch.
fn release(state: &Path, id: &str, path: &Path) -> Result<(), String> {
    ledger::release(state, id).map_err(|e| e.to_string())?;
    fs::remove_file(path).map_err(|e| e.to_string())
}
