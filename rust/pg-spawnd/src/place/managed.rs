//! Admission for the compatibility seat launcher, using the shared live chooser.
use super::live::{candidate, print_json};
use pg_worker_core::{
    admission::{ledger, live, Choice, RunClass},
    lockfile,
    run::{
        record::{run_dir, valid_run_id},
        record_file::{read_json, ReadError, MAX_RECORD_BYTES},
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use serde::{Deserialize, Serialize};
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
    local: Option<String>,
    local_refusal: Option<String>,
    remotes: BTreeMap<String, Option<String>>,
    checkout: Option<PathBuf>,
    preview: bool,
    key: Value,
    previous: Option<String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
struct Owner {
    pid: u32,
    start: u64,
}

#[derive(Deserialize, Serialize)]
struct Pending {
    owner: Owner,
    dispatched: bool,
    local: bool,
}

/// Bind an adapter invocation to a live process, even across PID reuse.
fn owner(pid: &str) -> Result<Owner, String> {
    let pid = pid.parse().map_err(|_| "invalid dispatch owner PID")?;
    let start = process_start(pid).ok_or("cannot identify the dispatch owner process")?;
    Ok(Owner { pid, start })
}

#[cfg(target_os = "linux")]
fn process_start(pid: u32) -> Option<u64> {
    pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid)
}

#[cfg(windows)]
fn process_start(pid: u32) -> Option<u64> {
    pg_worker_core::run::group_windows::creation_time(pid)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn process_start(_: u32) -> Option<u64> {
    None
}

/// Require positive evidence before replacing the owner's dispatch claim.
fn owner_gone(owner: Owner) -> bool {
    #[cfg(unix)]
    {
        pg_spawnd::unix_process::pid_gone(owner.pid, Some(owner.start))
    }
    #[cfg(windows)]
    {
        use pg_worker_core::slots::{GroupLiveness, JobLiveness, ProcessState};
        JobLiveness.process_state(owner.pid, owner.start) == ProcessState::Dead
    }
    #[cfg(not(any(unix, windows)))]
    false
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
                Err(error) => return print_json(out, &refusal(&request.role, &error)),
            };
            print_json(
                out,
                &admit(Path::new(state), request, &registry, registry_path, pid)?,
            )
        }
        [state, operation, pid, id] if valid_run_id(id) => {
            update(Path::new(state), id, owner(pid)?, operation)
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
        return Ok(placement(choose(None)?, None));
    }
    let owner = owner(pid)?;
    let id = format!("run-{}", pg_spawnd::pyjson::card_hash(&request.key));
    let directory = state.join("placement").join("managed");
    ensure_private_dir(&directory).map_err(|e| e.to_string())?;
    let path = directory.join(format!("{id}.json"));
    let _lock = lockfile::lock_private(&path.with_extension("lock"), Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    let mut retrying_local_start = false;
    match read_json(&path) {
        Ok(prior) => {
            if let Some(settled) = reconcile(state, &id, &path, &prior)? {
                return Ok(replay(state, &settled).map_or_else(
                    || refusal(&request.role, "the saved placement run is unavailable"),
                    |mut record| {
                        record["_placement_replay"] = json!(true);
                        json!({"receipt": record})
                    },
                ));
            }
            let recoverable = serde_json::from_value::<Pending>(prior).is_ok_and(|pending| {
                let continuing = pending.owner == owner && request.previous.as_deref() == Some(&id);
                // A caller reenters local admission only after native startup refuses a writer slot.
                retrying_local_start = continuing && pending.local && pending.dispatched;
                (!pending.dispatched && owner_gone(pending.owner))
                    || (continuing && !pending.dispatched)
                    || retrying_local_start
            });
            if !recoverable {
                return Ok(refusal(
                    &request.role,
                    "an identical card already holds dispatch ownership",
                ));
            }
            release(state, &id, &path)?;
        }
        Err(ReadError::Missing) => {}
        Err(ReadError::Invalid) => return Err("unreadable managed placement receipt".into()),
    }
    let mut pending = Pending {
        owner,
        dispatched: false,
        local: false,
    };
    write_receipt(&path, &pending)?;
    let choice = match choose(Some(&id)) {
        Ok(choice) => choice,
        Err(error) => {
            release(state, &id, &path)?;
            return Ok(refusal(&request.role, &error));
        }
    };
    if choice.host.is_none() {
        release(state, &id, &path)?;
        return Ok(refusal(&request.role, &reason(&choice)));
    }
    pending.local = choice.host == request.local;
    pending.dispatched = pending.local && retrying_local_start;
    if let Err(error) = write_receipt(&path, &pending) {
        release(state, &id, &path)?;
        return Err(error);
    }
    Ok(placement(choice, Some(&id)))
}

/// Use the registry's per-role ramp, preserving caller restrictions without probing denied hosts.
fn choose(
    state: &Path,
    request: &Request,
    registry: &pg_worker_core::hosts::HostRegistry,
    registry_path: &Path,
    id: Option<&str>,
) -> Result<Choice, String> {
    let class = match request.role.as_str() {
        "implement" | "check" => RunClass::Writer,
        "review" => RunClass::Reviewer,
        "research" => RunClass::Research,
        "orchestrate" => RunClass::SessionOrchestrate,
        _ => return Err("unknown managed placement role".into()),
    };
    let local = registry.self_host();
    if Some(local.id.as_str()) != request.local.as_deref() {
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
    let fleet = live::Fleet::new(state, registry, &candidates);
    let mut input = fleet
        .read(|id| live::local_probe(id, request.checkout.as_deref(), registry_path))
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

/// Advance the current owner's dispatch state or settle its durable receipt.
fn update(state: &Path, id: &str, owner: Owner, operation: &str) -> Result<(), String> {
    let path = state
        .join("placement")
        .join("managed")
        .join(format!("{id}.json"));
    let _lock = lockfile::lock_private(&path.with_extension("lock"), Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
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
    if pending.owner != owner {
        return Err("dispatch ownership changed".into());
    }
    match operation {
        "arm" if !pending.dispatched => {
            pending.dispatched = true;
            write_receipt(&path, &pending)
        }
        "decline" if pending.dispatched => {
            pending.dispatched = false;
            write_receipt(&path, &pending)
        }
        "settle" => match reconcile(state, id, &path, &prior)? {
            Some(_) => Ok(()),
            None if !pending.dispatched
                || pending.local
                    && run_receipts(state, id).any(|record| record["status"] == "refused") =>
            {
                release(state, id, &path)
            }
            None => Err("dispatch has no durable launch receipt; ownership retained".into()),
        },
        _ => Err("invalid dispatch state transition".into()),
    }
}

/// Confirm a started run from origin records before recovering or releasing the claim.
fn reconcile(state: &Path, id: &str, path: &Path, prior: &Value) -> Result<Option<Value>, String> {
    if prior["run_id"].is_string() {
        return Ok(Some(prior.clone()));
    }
    let receipt = run_receipts(state, id).find(|record| {
        matches!(
            record["status"].as_str(),
            Some("running" | "completed" | "unknown")
        ) || record["pid"].as_u64().is_some_and(|pid| pid != 0)
            || record["status"] == "failed"
                && (record["run_kind"] == "check" || record["overflow_remote"] == true)
    });
    receipt
        .map(|record| {
            let group = &record["plan"]["seat_coverage"][0]["seat_group"];
            let settled = json!({"run_id":record["run_id"], "seat_group":group});
            write_receipt(path, &settled)?;
            Ok(settled)
        })
        .transpose()
}

/// Find origin records carrying this run's exact placement ID.
fn run_receipts<'a>(state: &Path, id: &'a str) -> impl Iterator<Item = Value> + 'a {
    crate::records::run_record_paths(state)
        .filter_map(|path| read_json(&path).ok())
        .filter(move |record| {
            record["placement"]["reservation_id"] == id
                && record["run_id"].as_str().is_some_and(valid_run_id)
        })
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
