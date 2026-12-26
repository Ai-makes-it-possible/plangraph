//! Admission for the compatibility seat launcher, using the shared live chooser.
use super::live::{candidate, local_probe, placement_registry, print_json};
use pg_worker_core::{
    admission::{ledger, live, Choice, RunClass},
    lockfile,
    run::{
        record::{run_dir, valid_run_id},
        record_file::{read_json, ReadError, MAX_RECORD_BYTES},
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
struct Request {
    role: String,
    local: String,
    local_refusal: Option<String>,
    remotes: BTreeMap<String, Option<String>>,
    checkout: Option<PathBuf>,
    preview: bool,
    key: Value,
}

/// Accept the seat adapter's candidate restrictions and keep card data off argv.
pub(super) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let input = io::stdin().lock().take(MAX_RECORD_BYTES + 1);
    match args {
        [state] => {
            let request =
                serde_json::from_reader(input).map_err(|_| "invalid managed placement request")?;
            print_json(out, &admit(Path::new(state), request)?)
        }
        [state, id] if valid_run_id(id) => settle(Path::new(state), id),
        _ => Err("invalid managed placement arguments".into()),
    }
}

/// Reserve once for a card on this origin. Receipt replay never gets a second start.
fn admit(state: &Path, request: Request) -> Result<Value, String> {
    if request.preview {
        return Ok(placement(choose(state, &request, None)?, None));
    }
    let id = format!("run-{}", crate::pyjson::card_hash(&request.key));
    let directory = state.join("placement").join("managed");
    ensure_private_dir(&directory).map_err(|e| e.to_string())?;
    let path = directory.join(format!("{id}.json"));
    let _lock = lockfile::lock_private(&path.with_extension("lock"), Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    match read_json(&path) {
        Ok(prior) => {
            return Ok(replay(state, &prior).map_or_else(
                || {
                    refusal(
                        &request.role,
                        "an identical card already holds dispatch ownership",
                    )
                },
                |mut record| {
                    record["_placement_replay"] = json!(true);
                    json!({"receipt": record})
                },
            ));
        }
        Err(ReadError::Missing) => {}
        Err(ReadError::Invalid) => return Err("unreadable managed placement receipt".into()),
    }
    let choice = choose(state, &request, Some(&id))?;
    if choice.host.is_none() {
        return Ok(refusal(&request.role, &reason(&choice)));
    }
    if let Err(error) = atomic_write_private(&path, b"{}") {
        ledger::release(state, &id).map_err(|e| e.to_string())?;
        return Err(error.to_string());
    }
    Ok(placement(choice, Some(&id)))
}

/// Use the registry's per-role ramp, preserving caller restrictions without probing denied hosts.
fn choose(state: &Path, request: &Request, id: Option<&str>) -> Result<Choice, String> {
    let registry = placement_registry()?;
    let class = match request.role.as_str() {
        "implement" | "check" => RunClass::Writer,
        "review" => RunClass::Reviewer,
        "research" => RunClass::Research,
        "orchestrate" => RunClass::SessionOrchestrate,
        _ => return Err("unknown managed placement role".into()),
    };
    let local = registry.self_host();
    if local.id != request.local {
        return Err("managed placement origin does not match the local registry".into());
    }
    let hosts = std::iter::once((local.id.as_str(), request.local_refusal.as_deref())).chain(
        request
            .remotes
            .iter()
            .map(|(name, refusal)| (name.as_str(), refusal.as_deref())),
    );
    let mut candidates = Vec::new();
    let mut denied = BTreeMap::new();
    for (name, refusal) in hosts {
        let host = registry
            .resolve(name)
            .ok_or("unknown managed placement candidate")?;
        if let Some(refusal) = refusal {
            denied.insert(host.id.clone(), refusal.to_owned());
        } else {
            candidates.push(candidate(host));
        }
    }
    let fleet = live::Fleet::new(state, &registry, &candidates);
    let mut input = fleet
        .read(|id| {
            let mut probe = local_probe(id, &registry)?;
            if let Some(checkout) = &request.checkout {
                probe.read_checkout(checkout);
            }
            Some(probe)
        })
        .map_err(|e| e.to_string())?
        .request(class);
    let mut choice = match id {
        Some(id) => live::commit(state, input, id, None),
        None => ledger::preview(state, &mut input),
    }
    .map_err(|e| e.to_string())?;
    for (host, reason) in denied {
        choice
            .refusals
            .push(pg_worker_core::admission::Refusal { host, reason });
    }
    Ok(choice)
}

/// Pass only the receipt fields the launcher needs, including specific no-host evidence.
fn placement(choice: Choice, reservation_id: Option<&str>) -> Value {
    json!({"host":choice.host, "reason":reason(&choice), "free_mb":choice.free_mb, "reservation_id":reservation_id})
}

/// Combine the fleet verdict and per-host reasons for a refusal receipt.
fn reason(choice: &Choice) -> String {
    if choice.host.is_none() {
        let reasons = choice
            .refusals
            .iter()
            .map(|row| format!("{}: {}", row.host, row.reason))
            .collect::<Vec<_>>()
            .join("; ");
        format!("{}; {reasons}", choice.reason)
    } else {
        choice.reason.clone()
    }
}

/// A terminal admission decline carries the reason and never starts a harness.
fn refusal(role: &str, reason: &str) -> Value {
    json!({"receipt": {"run_id":pg_worker_core::run::record::new_run_id(),
        "role":role, "status":"refused", "exit_code":2, "reason":reason, "error":reason,
        "placement":{"host":null, "free_mb":null, "reason":reason}}})
}

/// Keep the origin run receipt, or release capacity when startup did not produce a run.
fn settle(state: &Path, id: &str) -> Result<(), String> {
    let path = state
        .join("placement")
        .join("managed")
        .join(format!("{id}.json"));
    let _lock = lockfile::lock_private(&path.with_extension("lock"), Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    match read_json(&path) {
        Ok(receipt) if receipt["run_id"].is_string() => return Ok(()),
        Ok(_) => {}
        Err(ReadError::Missing) => return Ok(()),
        Err(ReadError::Invalid) => return Err("unreadable managed placement receipt".into()),
    }
    let receipt = crate::records::run_record_paths(state)
        .filter_map(|path| read_json(&path).ok())
        .find(|record| {
            record["placement"]["reservation_id"] == id
                && record["run_id"].as_str().is_some_and(valid_run_id)
                && (matches!(
                    record["status"].as_str(),
                    Some("running" | "completed" | "unknown")
                ) || record["pid"].as_u64().is_some_and(|pid| pid != 0))
        });
    if let Some(record) = receipt {
        let group = &record["plan"]["seat_coverage"][0]["seat_group"];
        let bytes = serde_json::to_vec(&json!({"run_id":record["run_id"], "seat_group":group}))
            .map_err(|e| e.to_string())?;
        atomic_write_private(&path, &bytes).map_err(|e| e.to_string())
    } else {
        ledger::release(state, id).map_err(|e| e.to_string())?;
        fs::remove_file(&path).map_err(|e| e.to_string())
    }
}

/// Load the published run or the current members of its original review group.
fn replay(state: &Path, receipt: &Value) -> Option<Value> {
    let read_run = |id: &str| {
        let path = run_dir(state, id).ok()?.join("record.json");
        let run = read_json(&path).ok()?;
        (run["run_id"] == id).then_some(run)
    };
    let id = receipt["run_id"].as_str()?;
    let Some(group) = receipt["seat_group"].as_str() else {
        return read_run(id);
    };
    let suffix = group.strip_prefix("seats-")?;
    if suffix.len() != 32 || !suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let path = state.join("seat-groups").join(format!("{group}.json"));
    let mut receipt = read_json(&path).ok()?;
    let ids = receipt["runs"].as_array()?;
    if receipt["seat_group"] != group
        || !(ids.iter().any(|value| value == id) || receipt["replaced_run"] == id)
    {
        return None;
    }
    let runs = ids
        .iter()
        .map(|id| read_run(id.as_str()?))
        .collect::<Option<Vec<_>>>()?;
    receipt["seats"] = json!(runs);
    Some(receipt)
}
