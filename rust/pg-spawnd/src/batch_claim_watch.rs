//! Maintain the placed writer's epoch lease from the serving process.
//! Only admissions for claims acquired by the placed launcher participate.
use super::{
    batch_services::{launch_owned, Grant, Services},
    launch_claim::{self, pending},
};
use pg_worker_core::{
    lockfile,
    run::{
        chain_record::{self, Admission, Landing, LandingQueue, Receipt, Step},
        record::{run_dir, valid_run_id},
        record_io::ensure_private_dir,
    },
};
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) struct ClaimWatch {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ClaimWatch {
    /// One daemon maintains leases for admissions in this local run state.
    pub(crate) fn start(state: &Path) -> Option<Self> {
        if std::env::var_os("PG_URL").is_none() {
            eprintln!("batch claim watch unavailable: PG_URL unset");
            return None;
        }
        let guard = if state.is_dir() {
            Some(watch_lock(state)?)
        } else {
            None
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let state = state.to_owned();
        let thread = thread::spawn(move || {
            let _guard = if let Some(guard) = guard {
                guard
            } else {
                while !state.is_dir() {
                    if stopping.load(Ordering::Acquire) {
                        return;
                    }
                    thread::park_timeout(Duration::from_secs(1));
                }
                let Some(guard) = watch_lock(&state) else {
                    return;
                };
                guard
            };
            while !stopping.load(Ordering::Acquire) {
                for path in crate::records::run_record_paths(&state) {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(run) = path
                        .parent()
                        .and_then(Path::file_name)
                        .and_then(|run| run.to_str())
                        .filter(|run| valid_run_id(run))
                    else {
                        continue;
                    };
                    if let Err(error) = maintain_batch_claim(&state, run, &path) {
                        eprintln!("batch claim alarm for {run}: {error}");
                    }
                }
                thread::park_timeout(Duration::from_secs(30));
            }
        });
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

/// Maintain the saved claim using Keeper under the original writer run identity.
pub(crate) fn maintain_batch_claim(state: &Path, run: &str, path: &Path) -> Result<(), String> {
    maintain(state, run, path, chrono::Utc::now(), |admission| {
        launch_claim::services(
            admission.common.repository.clone(),
            &admission.common.batch_id,
            admission.detail.base_commit.clone(),
            &admission.common.writer_run_id,
            state.into(),
        )
    })
}

/// Reserve maintenance ownership once a launcher or explicit recovery creates state.
fn watch_lock(state: &Path) -> Option<lockfile::LockGuard> {
    let directory = state.join("run-lifecycle");
    ensure_private_dir(&directory)
        .map_err(|error| eprintln!("batch claim watch unavailable: {error}"))
        .ok()?;
    lockfile::try_lock(&directory.join("batch-claim-watch.lock"))
        .map_err(|error| eprintln!("batch claim watch unavailable: {error}"))
        .ok()?
}

impl Drop for ClaimWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            // A Keeper request can be in flight when serve shuts down. Its epoch fences the
            // old request, and its owned lock prevents the next daemon from overlapping it.
        }
    }
}

/// Compare the saved landing/queue roster with the admitted writer.
fn same_batch<T>(receipt: &Receipt<T>, admission: &Receipt<Admission>) -> bool {
    receipt.common.batch_id == admission.common.batch_id
        && receipt.common.writer_run_id == admission.common.writer_run_id
        && receipt.common.items == admission.common.items
        && receipt.common.repository == admission.common.repository
}

const LANDING_EXPIRED: &str = "successful writer has no landing receipt after 48 hours";
const INTERRUPTION_EXPIRED: &str = "interrupted writer did not resume within six hours";
pub(super) const KEEPER_CLAIM_ENDED: &str = "Keeper no longer holds every saved batch epoch";

#[derive(Clone, Copy)]
enum WriterState {
    RegisteringFailed,
    Active,
    Ended,
    Written(chrono::DateTime<chrono::Utc>),
    Interrupted(chrono::DateTime<chrono::Utc>),
}

/// Decide from durable status and the last step time whether to keep renewing this claim.
fn release_reason(
    writer: WriterState,
    admission: &Receipt<Admission>,
    landing: Option<&Receipt<Landing>>,
    queue: Option<&Receipt<LandingQueue>>,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<&'static str> {
    if let Some(queue) = queue.filter(|queue| same_batch(queue, admission)) {
        match queue.common.state.as_str() {
            "merged" => return Some("landing merged"),
            "refused" => return Some("landing refused"),
            _ => {}
        }
    }
    match writer {
        WriterState::RegisteringFailed => Some("writer registration did not finish"),
        WriterState::Ended => Some("writer ended before landing handoff"),
        WriterState::Active => None,
        WriterState::Written(last_saved) => {
            let handed_over = landing.is_some_and(|landing| same_batch(landing, admission))
                || queue.is_some_and(|queue| same_batch(queue, admission));
            (!handed_over && now - last_saved >= chrono::TimeDelta::hours(48))
                .then_some(LANDING_EXPIRED)
        }
        WriterState::Interrupted(last_saved) => {
            if landing.is_some_and(|landing| same_batch(landing, admission)) {
                return None;
            }
            (now - last_saved >= chrono::TimeDelta::hours(6)).then_some(INTERRUPTION_EXPIRED)
        }
    }
}

/// The most recent saved step or activation starts the claim's grace period.
fn last_saved_step(
    journal: &Value,
    record: &Value,
    admitted: chrono::DateTime<chrono::Utc>,
) -> chrono::DateTime<chrono::Utc> {
    let step = journal["rows"]
        .as_array()
        .and_then(|rows| rows.last()?["stage"]["ended_at_ms"].as_i64())
        .and_then(chrono::DateTime::from_timestamp_millis);
    let started = record["started"]
        .as_f64()
        .and_then(|time| chrono::DateTime::from_timestamp_millis((time * 1_000.0) as i64));
    [Some(admitted), step, started]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(admitted)
}

/// Read a decision that reached its last durable batch step before the supervisor disappeared.
fn saved_decision(
    path: &Path,
    journal: Value,
    admission: &Receipt<Admission>,
) -> Option<pg_spawnd::step_runner::Outcome> {
    use pg_spawnd::step_runner::{Inputs, Runner};
    let request =
        pg_spawnd::record_file::read_json(&path.with_file_name("native-request.json")).ok()?;
    let inputs = Inputs {
        repo: admission.common.repository.clone(),
        batch_key: request["card"]["batch_steps"]["batch_key"].as_str()?.into(),
        items: admission
            .common
            .items
            .iter()
            .map(|item| item.key.clone())
            .collect(),
        base: admission.detail.base_commit.clone(),
        brief: path.with_file_name("batch-brief.md").to_str()?.into(),
    };
    let steps = serde_json::from_value(journal).ok()?;
    // The run replays under the limit its start record carries.
    let limits = pg_spawnd::batch_steps_cli::review_limits(
        pg_worker_core::fix_rounds::review_limit(request["record"]["round_limit"].as_u64()),
    )
    .ok()?;
    Runner::resume(inputs, limits, steps).ok()?.terminal()
}

/// A journal of an older worker can end at the fourth REQUEST_CHANGES without its replan: that
/// worker stopped at a later round. Queue the replan before the claim is released; a repeat
/// changes nothing, and a refusal keeps the claim for the next pass.
fn queue_exhausted_replan(
    state: &Path,
    path: &Path,
    owner: Option<&Value>,
    admission: &Receipt<Admission>,
) -> Result<(), String> {
    use crate::native_writer::rounds::{Checkpoint, Proof};
    use pg_spawnd::step_runner::Outcome;
    // Only a bound, settled step list of a run held to the limit can finish the run; a list the
    // command replay would refuse changes nothing.
    let Some(record) = owner.filter(|record| crate::native_writer::rounds::limited(record)) else {
        return Ok(());
    };
    let verified = match pg_spawnd::batch_steps_cli::verified_journal(path.parent().unwrap_or(path))
    {
        Ok(verified) => verified,
        // The replay command settles a step that was in flight; the claim stays until it has.
        Err(reason) if reason.contains("in flight") => return Err(reason),
        Err(_) => return Ok(()),
    };
    if !matches!(
        saved_decision(path, verified, admission),
        Some(Outcome::FixRoundsExhausted { .. })
    ) {
        return Ok(());
    }
    let proof = Proof::Checkpoint(Checkpoint::exhausted());
    if crate::native_writer::rounds::final_stop(record, &proof).is_err() {
        return Ok(());
    }
    if let Some(running) = owner.filter(|record| record["status"] == "running") {
        // The return worker settles only a finished run: save the stop a live supervisor would have.
        let mut stopped = running.clone();
        let reason = "round_cap: writer fix rounds exhausted";
        stopped["status"] = serde_json::json!("failed");
        stopped["exit_code"] = serde_json::json!(5);
        stopped["reason"] = serde_json::json!(reason);
        stopped["error"] = serde_json::json!(reason);
        stopped["round_stop"] = serde_json::json!("round_cap");
        stopped["ended"] = serde_json::json!(pg_worker_core::run::finalize::now());
        pg_worker_core::run::lifecycle::publish(state, path, &stopped)
            .map_err(|error| error.to_string())?;
    }
    queue_round_cap(state, owner, admission, &proof)
}

/// Queue the replan of the repair limit for the batch of `admission`.
fn queue_round_cap(
    state: &Path,
    owner: Option<&Value>,
    admission: &Receipt<Admission>,
    proof: &crate::native_writer::rounds::Proof,
) -> Result<(), String> {
    let Some(stopped) =
        owner.filter(|record| crate::native_writer::rounds::final_stop(record, proof).is_ok())
    else {
        return Ok(());
    };
    if crate::native_writer::rounds::tracked(stopped) {
        // A handoff still pending keeps the claim: the next pass retries it.
        return match crate::native_writer::rounds::stop_claimed(state, stopped, proof)? {
            Some("pending") => Err("replan handoff pending; claim kept".into()),
            _ => Ok(()),
        };
    }
    let message = |error: crate::errors::ToolError| error.into_error_data().message.to_string();
    // The ledger the run's own record belongs to, as the return job finds its original by it.
    let batch = owner
        .and_then(crate::round_progress::ledger_identity)
        .unwrap_or(&admission.common.batch_id);
    let item = &admission
        .common
        .items
        .first()
        .ok_or("batch claim has no item")?
        .key;
    let findings =
        crate::round_replan_ports::last_round_findings(state, batch, None).map_err(message)?;
    let queued = match owner.and_then(|record| record["run_id"].as_str()) {
        Some(run) => crate::round_replan::enqueue_native_return(
            state,
            batch,
            item,
            "round_cap",
            &findings,
            run,
        ),
        None => crate::round_replan::enqueue_return(state, batch, item, "round_cap", &findings),
    };
    queued.map(|_| ()).map_err(message)
}

/// Distinguish a saved terminal decision from the supervisor disappearing mid-step.
fn writer_state(
    path: &Path,
    row: Option<&Value>,
    journal: &Value,
    before_first_step: bool,
    admission: &Receipt<Admission>,
) -> WriterState {
    let Some(row) = row else {
        return WriterState::RegisteringFailed;
    };
    let lost_supervisor = row["status"] == "running" && crate::records::supervisor_gone(row);
    let interrupted = row["reason"] == "orphaned"
        || row["status"] == "orphaned"
        || pg_worker_core::run::record::native_supervisor_signalled(row)
        || lost_supervisor;
    // Registration can publish a running record before the supervisor saves its PID.
    // Only a recorded end or a proven interruption ends an unstarted writer.
    let terminal = row["ended"].is_number()
        || row["status"]
            .as_str()
            .is_some_and(pg_worker_core::run::record::is_terminal_status);
    if before_first_step && (terminal || interrupted) {
        return WriterState::Ended;
    }
    if row["status"] == "cancelled" {
        return WriterState::Ended;
    }
    let interrupted = interrupted
        || row["status"] == "running" && row["pid"].is_null() && row["supervisor_pid"].is_null();
    let written = row["status"] == "completed"
        && row["final_head"].as_str().is_some_and(|head| {
            head != admission.detail.base_commit
                && matches!(head.len(), 40 | 64)
                && head.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
    if interrupted || written {
        let last_saved = last_saved_step(journal, row, admission.common.time);
        if written {
            return WriterState::Written(last_saved);
        }
        return match saved_decision(path, journal.clone(), admission) {
            Some(pg_spawnd::step_runner::Outcome::Joined { .. }) => {
                WriterState::Written(last_saved)
            }
            Some(_) => WriterState::Ended,
            None => WriterState::Interrupted(last_saved),
        };
    }
    if crate::run_owner_client::settled(row)
        || (row["ended"].is_number()
            && matches!(
                row["status"].as_str(),
                Some("finished" | "blocked" | "failed")
            ))
    {
        return WriterState::Ended;
    }
    WriterState::Active
}

/// Before the first step, a failed start has no saved work to resume.
fn not_started(journal: &Value) -> bool {
    journal.is_null() || journal["rows"].as_array().is_some_and(Vec::is_empty)
}

/// Missing journals are normal before startup. An unreadable journal cannot prove that fact.
fn step_journal(path: &Path) -> Result<Value, String> {
    match pg_spawnd::record_file::read_json(&path.with_file_name("batch-steps.json")) {
        Ok(journal) if journal["rows"].is_array() => Ok(journal),
        Err(pg_spawnd::record_file::ReadError::Missing) => Ok(Value::Null),
        _ => Err("writer batch step journal unreadable".into()),
    }
}

/// Only locally authored admissions can control Keeper epochs on this machine.
fn local_admission(state: &Path, run: &str) -> Result<Option<Receipt<Admission>>, String> {
    let admission =
        chain_record::read::<Admission>(state, run).map_err(|error| error.to_string())?;
    Ok(admission.filter(|row| {
        row.common.state == "admitted"
            && launch_owned(&row.detail)
            && chain_record::owned(state, run, false).contains_key(Admission::FILE)
    }))
}

/// Reconcile a local admission for claims acquired by its launcher.
pub(super) fn maintain(
    state: &Path,
    run: &str,
    path: &Path,
    now: chrono::DateTime<chrono::Utc>,
    services: impl FnOnce(&Receipt<Admission>) -> Services,
) -> Result<(), String> {
    let failure = crate::lane_admit::start_failure(path)?;
    if let Some(reason) = failure {
        let cleanup = if let Some(admission) = local_admission(state, run)? {
            let service = services(&admission);
            release(state, admission, &service, &reason, now, None, false)
        } else if let Some(released) = chain_record::read::<Admission>(state, run)
            .map_err(|error| error.to_string())?
            .filter(|row| row.common.state == "released")
        {
            // An earlier pass may have saved the receipt before its notification stalled.
            chain_record::write(state, &released).map_err(|error| error.to_string())
        } else {
            Ok(())
        };
        let publication = crate::lane_admit::settle_failed_start(state, path, &reason);
        if cleanup.and(publication)?["status"] != "running" {
            crate::lane_admit::clear_start_failure(path).map_err(|error| error.to_string())?;
        }
        return Ok(());
    }
    if local_admission(state, run)?.is_none() {
        return pending::maintain_local(state, run, Instant::now() + Duration::from_secs(120));
    }
    // A launcher holds its batch lock through publication, independently of other launches.
    let _registration = if matches!(
        pg_spawnd::record_file::read_json(path),
        Err(pg_spawnd::record_file::ReadError::Missing)
    ) {
        let Some(admission) = local_admission(state, run)? else {
            return Ok(());
        };
        let lock = launch_claim::lock_path(
            state,
            &admission.common.batch_id,
            admission.detail.implicit_launch.as_deref(),
        );
        ensure_private_dir(lock.parent().expect("batch lock directory"))
            .map_err(|error| error.to_string())?;
        let Some(lock) = lockfile::try_lock(&lock).map_err(|error| error.to_string())? else {
            return Ok(());
        };
        Some(lock)
    } else {
        None
    };
    let Some(_guard) = maintenance_lock(state, run)? else {
        return Ok(());
    };
    let Some(admission) = local_admission(state, run)? else {
        return Ok(());
    };
    let read_owner = || match pg_spawnd::record_file::read_json(path) {
        Ok(record) => Ok(Some(record)),
        Err(pg_spawnd::record_file::ReadError::Missing) => Ok(None),
        Err(pg_spawnd::record_file::ReadError::Invalid) => {
            Err("writer record unreadable".to_owned())
        }
    };
    let record = read_owner()?;
    let local_owner = |record: Option<&Value>| {
        let Some(record) = record else {
            return _registration.is_some();
        };
        let placed = record["host"].as_str().unwrap_or_default();
        let same_host = admission.detail.computer == placed
            || crate::worker_liveness::registry().is_ok_and(|registry| {
                registry
                    .resolve(placed)
                    .is_some_and(|entry| entry.id == admission.detail.computer)
            });
        same_host && !pg_worker_core::run::review_signal::is_origin_copy(record)
    };
    if !local_owner(record.as_ref()) {
        return Ok(());
    }
    let service = services(&admission);
    if let Some(reason) = record
        .as_ref()
        .and_then(crate::lane_admit::saved_start_failure)
        .filter(|reason| *reason != crate::lane_admit::ABANDONED)
    {
        // Earlier launchers could leave a failed receipt without the fence or a usable supervisor lock.
        return release(state, admission, &service, reason, now, None, false);
    }
    let queue =
        chain_record::read::<LandingQueue>(state, run).map_err(|error| error.to_string())?;
    let landing = chain_record::read::<Landing>(state, run).map_err(|error| error.to_string())?;
    let reason_to_release = |owner: Option<&Value>, journal: &Value| {
        let writer = writer_state(path, owner, journal, not_started(journal), &admission);
        release_reason(writer, &admission, landing.as_ref(), queue.as_ref(), now)
    };
    if reason_to_release(record.as_ref(), &step_journal(path)?).is_some() {
        let Some(_supervisor) = crate::writer_control::try_supervisor_guard(path)? else {
            return Ok(());
        };
        let journal = step_journal(path)?;
        let owner = read_owner()?;
        if !local_owner(owner.as_ref()) {
            return Ok(());
        }
        if let Some(reason) = reason_to_release(owner.as_ref(), &journal) {
            queue_exhausted_replan(state, path, owner.as_ref(), &admission)?;
            release(state, admission, &service, reason, now, None, false)?;
            if matches!(reason, INTERRUPTION_EXPIRED | LANDING_EXPIRED) {
                eprintln!("batch claim alarm for {run}: {reason}");
            }
            return Ok(());
        }
    }
    let grants = admitted_grants(&admission)?;
    let items: Vec<_> = grants.iter().map(|grant| grant.key.clone()).collect();
    if service.reconcile_launch_grants(&items, &grants, &admission.detail.claimant)? {
        save_release(state, admission, KEEPER_CLAIM_ENDED, now, false)?;
    }
    Ok(())
}

/// Fence release against a concurrent abort or maintenance pass.
fn maintenance_lock(state: &Path, run: &str) -> Result<Option<lockfile::LockGuard>, String> {
    let directory = run_dir(state, run).map_err(|error| error.to_string())?;
    lockfile::try_lock(&directory.join("batch-claim-maintenance.lock"))
        .map_err(|error| error.to_string())
}

/// Return a registration's claim using its admission and the request that obtained it.
pub(crate) fn abort(
    state: &Path,
    run: &str,
    card: &Value,
    items: &[String],
    reason: &str,
    deadline: Instant,
) -> Result<(), String> {
    if local_admission(state, run)?.is_none() {
        return Ok(());
    }
    let directory = run_dir(state, run).map_err(|error| error.to_string())?;
    let _guard = lockfile::lock_for(
        &directory.join("batch-claim-maintenance.lock"),
        Duration::from_secs(10).min(deadline.saturating_duration_since(Instant::now())),
    )
    .map_err(|error| error.to_string())?;
    let Some(admission) = local_admission(state, run)? else {
        return Ok(());
    };
    launch_claim::bind(&admission, card, items)?;
    abort_admission(state, admission, reason, deadline, false)
}

/// A fenced start can return its exact saved grants without waiting for any local lock.
pub(crate) fn abort_failed_start(
    state: &Path,
    run: &str,
    reason: &str,
    deadline: Instant,
) -> Result<(), String> {
    let Some(admission) = local_admission(state, run)? else {
        return Ok(());
    };
    abort_admission(state, admission, reason, deadline, true).or_else(|error| {
        // The released receipt may already be saved while its lifecycle notification is pending.
        if local_admission(state, run)?.is_some() {
            Err(error)
        } else {
            eprintln!("batch release publication for {run}: {error}");
            Ok(())
        }
    })
}

/// Contact Keeper before recording the disposition in the local chain.
fn abort_admission(
    state: &Path,
    admission: Receipt<Admission>,
    reason: &str,
    deadline: Instant,
    defer_notification: bool,
) -> Result<(), String> {
    let service = launch_claim::services(
        admission.common.repository.clone(),
        &admission.common.batch_id,
        admission.detail.base_commit.clone(),
        &admission.common.writer_run_id,
        state.into(),
    );
    release(
        state,
        admission,
        &service,
        reason,
        chrono::Utc::now(),
        Some(deadline),
        defer_notification,
    )
}

fn admitted_grants(admission: &Receipt<Admission>) -> Result<Vec<Grant>, String> {
    let items: Vec<_> = admission
        .common
        .items
        .iter()
        .map(|item| item.key.clone())
        .collect();
    Services::admitted_grants(admission, &items)
}

/// Release the recorded epochs and persist the terminal disposition before another pass.
pub(super) fn release(
    state: &Path,
    admission: Receipt<Admission>,
    service: &Services,
    reason: &str,
    now: chrono::DateTime<chrono::Utc>,
    deadline: Option<Instant>,
    defer_notification: bool,
) -> Result<(), String> {
    service.release_claims(&admitted_grants(&admission)?, deadline)?;
    save_release(state, admission, reason, now, defer_notification)
}

/// Retire the local admission after its grants are released.
fn save_release(
    state: &Path,
    mut admission: Receipt<Admission>,
    reason: &str,
    now: chrono::DateTime<chrono::Utc>,
    defer_notification: bool,
) -> Result<(), String> {
    admission.common.state = "released".into();
    admission.common.reason = Some(reason.into());
    admission.common.time = now;
    admission.common.attempt += 1;
    if defer_notification {
        chain_record::write_deferred(state, &admission)
    } else {
        chain_record::write(state, &admission)
    }
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn claim_of(batch: &str) -> Receipt<Admission> {
        Receipt {
            common: chain_record::Common {
                schema: 1,
                batch_id: batch.into(),
                writer_run_id: "run-fixture".into(),
                repository: "demo/repo".into(),
                time: chrono::Utc::now(),
                attempt: 1,
                items: vec![chain_record::Item {
                    key: "demo:ONE".into(),
                    revision: "r1".into(),
                }],
                state: "admitted".into(),
                reason: None,
            },
            detail: Admission {
                implicit_launch: None,
                launch_claimed: Some(["demo:ONE".into()].into()),
                run_bound: false,
                claimant: "fixture".into(),
                epochs: [("demo:ONE".into(), 7)].into(),
                computer: "fixture".into(),
                branch: "refs/heads/lane/fixture".into(),
                base_commit: "1".repeat(40),
                reserved_head: None,
            },
        }
    }

    fn replan_jobs(state: &Path) -> Vec<Value> {
        std::fs::read_dir(state.join("replans"))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
            .collect()
    }

    /// A journal of an older worker that ended at its fourth REQUEST_CHANGES gets the replan of
    /// the repair limit queued, once, before its claim is released.
    #[test]
    fn an_exhausted_older_journal_queues_its_replan_once() {
        let admission = claim_of("fixture");
        for (owner, kind) in [
            (
                json!({"run_id":"run-fixture", "batch_key":"demo:BATCH", "round_item_key":"demo:ONE",
                    "round_pr":"https://forge/p/1", "round_limit":3}),
                "pr",
            ),
            (
                json!({"run_id":"run-fixture", "batch_key":"demo:BATCH", "round_limit":3}),
                "return",
            ),
            (json!({"run_id":"run-fixture", "round_limit":3}), "return"),
        ] {
            let root = tempfile::tempdir().unwrap();
            for _ in 0..2 {
                let proof = crate::native_writer::rounds::Proof::Checkpoint(
                    crate::native_writer::rounds::Checkpoint::exhausted(),
                );
                queue_round_cap(root.path(), Some(&owner), &admission, &proof).unwrap();
            }
            let jobs = replan_jobs(root.path());
            assert_eq!(jobs.len(), 1, "{owner}");
            assert_eq!(jobs[0]["reason"], "round_cap");
            assert_eq!(jobs[0]["kind"] == "return", kind == "return");
        }
    }

    #[test]
    /// Run maintenance twice after a terminal disposition and count the actual Keeper requests.
    fn maintain_renews_resumable_runs_and_releases_ended_runs_once() {
        exercise_maintenance();
    }

    /// Drive maintenance through the saved state and Keeper calls for each case.
    fn exercise_maintenance() {
        let now = chrono::Utc::now();
        for (case, status, head, handoff, queue, interrupted, release) in [
            ("live", "running", false, false, None, false, false),
            ("keeper-closed", "running", false, false, None, false, true),
            ("keeper-gone", "running", false, false, None, false, true),
            (
                "keeper-offline",
                "running",
                false,
                false,
                None,
                false,
                false,
            ),
            (
                "merged",
                "completed",
                true,
                true,
                Some("merged"),
                false,
                true,
            ),
            (
                "refused",
                "failed",
                true,
                true,
                Some("refused"),
                false,
                true,
            ),
            ("handed-over", "completed", true, true, None, false, false),
            ("finished", "completed", true, false, None, false, false),
            (
                "landing-expired",
                "completed",
                true,
                false,
                None,
                false,
                true,
            ),
            (
                "queued",
                "completed",
                true,
                false,
                Some("queued"),
                false,
                false,
            ),
            ("no-head", "completed", false, false, None, false, true),
            ("cancelled", "cancelled", true, true, None, false, true),
            ("signalled", "failed", false, false, None, true, false),
            ("failed", "failed", true, false, None, false, true),
            ("blocked", "failed", false, false, None, false, true),
            (
                "repair-rounds-used-up",
                "failed",
                true,
                false,
                None,
                false,
                true,
            ),
            ("interrupted", "orphaned", false, false, None, true, false),
            ("resume-owner", "running", false, false, None, false, true),
            ("expired", "orphaned", false, false, None, true, true),
            ("registration-failed", "", false, false, None, false, true),
        ] {
            let root = tempfile::tempdir().unwrap();
            let state = root.path();
            let run = "run-fixture";
            let dir = run_dir(state, run).unwrap();
            let path = dir.join("record.json");
            let base = "1".repeat(40);
            let started = now - chrono::TimeDelta::hours(50);
            let mut admission = Receipt {
                common: chain_record::Common {
                    schema: 1,
                    batch_id: "fixture".into(),
                    writer_run_id: run.into(),
                    repository: "demo/repo".into(),
                    time: started,
                    attempt: 1,
                    items: vec![chain_record::Item {
                        key: "demo:ONE".into(),
                        revision: "r1".into(),
                    }],
                    state: "admitted".into(),
                    reason: None,
                },
                detail: Admission {
                    implicit_launch: None,
                    launch_claimed: Some(["demo:ONE".into()].into()),
                    run_bound: false,
                    claimant: "fixture".into(),
                    epochs: [("demo:ONE".into(), 7)].into(),
                    computer: "fixture".into(),
                    branch: "refs/heads/lane/fixture".into(),
                    base_commit: base.clone(),
                    reserved_head: None,
                },
            };
            if case == "keeper-closed" {
                admission.common.items.push(chain_record::Item {
                    key: "demo:TWO".into(),
                    revision: "r2".into(),
                });
                admission.detail.epochs.insert("demo:TWO".into(), 8);
                admission
                    .detail
                    .launch_claimed
                    .as_mut()
                    .unwrap()
                    .insert("demo:TWO".into());
            }
            chain_record::write(state, &admission).unwrap();
            if !status.is_empty() {
                fs::write(&path, json!({"run_id":run, "status":status, "host":"fixture", "run_kind":"native-codex",
                    "started":started.timestamp(), "reason":case, "exit_code": (case == "signalled").then_some(-9), "pid": (status == "running" && case != "resume-owner").then_some(std::process::id()),
                    "supervisor_pid": (case == "resume-owner").then_some(1),
                    "supervisor_pid_start": (case == "resume-owner").then_some(1),
                    "registration_starter_pid": (case == "resume-owner").then_some(1),
                    "registration_starter_start": (case == "resume-owner").then_some(1),
                    "ended": (status != "running").then_some(now.timestamp()),
                    "final_head":if head { "2".repeat(40) } else { base.clone() },
                }).to_string()).unwrap();
            }
            if interrupted
                || matches!(
                    case,
                    "merged"
                        | "refused"
                        | "handed-over"
                        | "finished"
                        | "landing-expired"
                        | "queued"
                        | "no-head"
                        | "cancelled"
                        | "failed"
                        | "blocked"
                        | "repair-rounds-used-up"
                )
            {
                let step = if case == "landing-expired" {
                    now - chrono::TimeDelta::hours(48)
                } else if case == "expired" {
                    now - chrono::TimeDelta::hours(6)
                } else {
                    now - chrono::TimeDelta::seconds(31)
                };
                fs::write(
                    dir.join("batch-steps.json"),
                    json!({"rows":[{"stage":{"ended_at_ms":step.timestamp_millis()}}]}).to_string(),
                )
                .unwrap();
                fs::create_dir(dir.join("worktree")).unwrap();
                fs::write(dir.join("worktree/uncommitted"), "writer edit").unwrap();
            }
            let merged = queue == Some("merged");
            let landing = Landing {
                number: 7,
                reviewed_head: "2".repeat(40),
                merge_run_id: merged.then(|| "run-merge".into()),
                merge_commit: merged.then(|| "3".repeat(40)),
                merge_time: merged.then_some(now),
                since: started,
            };
            if handoff {
                let mut common = admission.common.clone();
                common.state = "handed over".into();
                chain_record::write(
                    state,
                    &Receipt {
                        common,
                        detail: landing.clone(),
                    },
                )
                .unwrap();
            }
            if let Some(queue) = queue {
                let mut common = admission.common.clone();
                common.state = queue.into();
                common.reason = (queue == "refused").then_some("fixture refusal".into());
                chain_record::write(
                    state,
                    &Receipt {
                        common,
                        detail: LandingQueue { landing },
                    },
                )
                .unwrap();
            }
            let heartbeat = match case {
                "keeper-closed" => {
                    r#"printf '%s\n' '{"results":[{"key":"demo:ONE","error":"locked"},{"key":"demo:TWO","epoch":8,"lease_until":"2099-01-01T00:00:00Z"}]}'; exit 2"#
                }
                "keeper-gone" => {
                    r#"printf '%s\n' '{"results":[{"key":"demo:ONE","error":"epoch_stale"}]}'; exit 2"#
                }
                "keeper-offline" => "exit 5",
                _ => {
                    r#"printf '%s\n' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}'"#
                }
            };
            crate::keeper_cli_fixture::bridge(state);
            pg_worker_core::executable_test_support::write_private_executable(
                state.join("pg"),
                format!(
                    r#"#!/bin/sh
printf '%s\n' "$1" >> calls
case "$1" in
release)
    case "$3:$PG_EPOCH" in
        demo:ONE:7) printf '%s\n' '{{"key":"demo:ONE"}}';;
        demo:TWO:8)
            grep -q '"state":"admitted"' runs/run-fixture/chain/admission.json || exit 98
            printf '%s\n' '{{"key":"demo:TWO"}}';;
        *) exit 97;;
    esac;;
heartbeat-batch) {heartbeat};;
*) exit 99;;
esac
"#
                ),
            );
            let service = |_: &Receipt<Admission>| {
                let mut service = launch_claim::services(
                    "demo/repo".into(),
                    "fixture",
                    base.clone(),
                    run,
                    state.into(),
                );
                service.tool_path = format!("{}:/usr/bin:/bin", state.display());
                service
            };
            let _registration = status.is_empty().then(|| {
                let lock = launch_claim::lock_path(state, "fixture", None);
                fs::create_dir_all(lock.parent().unwrap()).unwrap();
                lockfile::try_lock(&lock).unwrap().unwrap()
            });
            if _registration.is_some() {
                maintain(state, run, &path, now, service).unwrap();
                assert!(!state.join("calls").exists());
            }
            drop(_registration);
            if case == "resume-owner" {
                let _resume = crate::writer_control::supervisor_guard(&path).unwrap();
                maintain(state, run, &path, now, service).unwrap();
                assert!(!state.join("calls").exists());
                assert_eq!(
                    chain_record::read::<Admission>(state, run).unwrap(),
                    Some(admission.clone())
                );
            }
            for _ in 0..2 {
                let result = maintain(state, run, &path, now, service);
                if case == "keeper-offline" {
                    assert!(result.unwrap_err().contains("heartbeat-batch"));
                } else {
                    result.unwrap();
                }
            }
            let saved = chain_record::read::<Admission>(state, run)
                .unwrap()
                .unwrap();
            let calls = fs::read_to_string(state.join("calls"));
            if release {
                assert_eq!(saved.common.state, "released", "{case}");
                if matches!(case, "keeper-closed" | "keeper-gone") {
                    let expected = if case == "keeper-closed" {
                        "heartbeat-batch\nrelease\n"
                    } else {
                        "heartbeat-batch\n"
                    };
                    assert_eq!(calls.unwrap(), expected, "{case}");
                    assert_eq!(saved.common.reason.as_deref(), Some(KEEPER_CLAIM_ENDED));
                    assert_eq!(saved.common.attempt, 2);
                } else {
                    assert_eq!(calls.unwrap(), "release\n", "{case}");
                }
                if case == "landing-expired" {
                    assert_eq!(saved.common.reason.as_deref(), Some(LANDING_EXPIRED));
                }
            } else {
                assert_eq!(saved, admission, "{case}");
                assert_eq!(
                    calls.unwrap(),
                    "heartbeat-batch\nheartbeat-batch\n",
                    "{case}"
                );
            }
        }
    }
}
