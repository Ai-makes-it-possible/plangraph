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
    #[serde(default)]
    attempt: Option<String>,
}

/// Bind an adapter invocation to a live process, even across PID reuse.
fn owner(pid: &str) -> Result<Owner, String> {
    let pid = pid.parse().map_err(|_| "invalid dispatch owner PID")?;
    owner_at(pid)
}

fn owner_at(pid: u32) -> Result<Owner, String> {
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

#[cfg(target_os = "linux")]
fn parent_pid(child: Owner) -> Option<u32> {
    pg_worker_core::run::group_unix::proc_parent(Path::new("/proc"), child.pid, child.start)
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn parent_pid(child: Owner) -> Option<u32> {
    pg_worker_core::orphan_keepalives::process_parent(child.pid, child.start)
}

#[cfg(not(any(target_os = "linux", all(windows, target_arch = "x86_64"))))]
fn parent_pid(_: Owner) -> Option<u32> {
    None
}

/// Match both process generations when a reservation crosses a process boundary.
fn direct_child(parent: Owner, child: Owner) -> bool {
    parent.start <= child.start
        && parent_pid(child) == Some(parent.pid)
        && process_start(parent.pid) == Some(parent.start)
        && !owner_gone(parent)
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
        return Ok(placement(choose(None)?, None, None));
    }
    let owner = owner(pid)?;
    let id = format!("run-{}", pg_spawnd::pyjson::card_hash(&request.key));
    let path = managed_path(state, &id);
    ensure_private_dir(path.parent().expect("managed receipt directory"))
        .map_err(|e| e.to_string())?;
    let _lock = lock_receipt(&path)?;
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
                (owner_gone(pending.owner)
                    && (!pending.dispatched || confirmed_non_start(state, &id, &pending, true)))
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
        attempt: Some(pg_worker_core::run::record::new_run_id()),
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
    Ok(placement(choice, Some(&id), pending.attempt.as_deref()))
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
fn placement(choice: Choice, reservation_id: Option<&str>, attempt: Option<&str>) -> Value {
    json!({"host":choice.host, "reason":reason(&choice), "free_mb":choice.free_mb,
        "reservation_id":reservation_id, "reservation_attempt":attempt})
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
    if pending.owner != owner {
        if operation == "arm"
            && pending.local
            && pending.dispatched
            && direct_child(pending.owner, owner)
        {
            pending.owner = owner;
            return write_receipt(&path, &pending);
        }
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
            None if !pending.dispatched || confirmed_non_start(state, id, &pending, false) => {
                release(state, id, &path)
            }
            None => Err("dispatch has no durable launch receipt; ownership retained".into()),
        },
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

fn has_pid(value: &Value) -> bool {
    value.as_u64().is_some_and(|pid| pid != 0)
}

fn native_without_pid(record: &Value) -> bool {
    record["run_kind"] == "native-codex"
        && !has_pid(&record["pid"])
        && !has_pid(&record["remote_process"]["pid"])
}

fn remote_creation_failed(record: &Value) -> bool {
    record["overflow_remote"] == true
        && record["status"] == "failed"
        && record["reason"] == "native worker launch failed"
        && native_without_pid(record)
}

/// A failed creation, or a local PID-less record whose owner died, permits a retry.
fn confirmed_non_start(state: &Path, id: &str, pending: &Pending, owner_dead: bool) -> bool {
    run_receipts(state, id, pending.attempt.as_deref()).any(|record| {
        if pending.local {
            record["status"] == "refused"
                || native_without_pid(&record) && (record["status"] == "failed" || owner_dead)
        } else {
            remote_creation_failed(&record)
        }
    })
}

fn launched(record: &Value) -> bool {
    if native_without_pid(record)
        && (record["overflow_remote"] != true || remote_creation_failed(record))
    {
        return false;
    }
    matches!(
        record["status"].as_str(),
        Some("running" | "completed" | "unknown")
    ) || has_pid(&record["pid"])
        || has_pid(&record["remote_process"]["pid"])
        || record["status"] == "failed"
            && (record["run_kind"] == "check" || record["overflow_remote"] == true)
}

/// Confirm a started run from origin records before recovering or releasing the claim.
fn reconcile(state: &Path, id: &str, path: &Path, prior: &Value) -> Result<Option<Value>, String> {
    if prior["run_id"].is_string() {
        return Ok(Some(prior.clone()));
    }
    let receipt = run_receipts(state, id, prior["attempt"].as_str()).find(launched);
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
fn run_receipts<'a>(
    state: &Path,
    id: &'a str,
    attempt: Option<&'a str>,
) -> impl Iterator<Item = Value> + 'a {
    crate::records::run_record_paths(state)
        .filter_map(|path| read_json(&path).ok())
        .filter(move |record| {
            record["placement"]["reservation_id"] == id
                && record["placement"]["reservation_attempt"].as_str() == attempt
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
