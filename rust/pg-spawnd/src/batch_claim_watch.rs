//! Maintain the placed writer's epoch lease from the serving process.
//! The launcher only returns epochs it acquired. The holder of a handoff keeps its
//! own epochs, and a daemon using a different login only confirms them.
use super::{
    batch_services::{ClaimCheck, Grant, Services},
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
                    let services = |admission: &Receipt<Admission>| {
                        launch_claim::services(
                            admission.common.repository.clone(),
                            &admission.common.batch_id,
                            admission.detail.base_commit.clone(),
                            run,
                            state.clone(),
                        )
                    };
                    if let Err(error) = maintain(&state, run, &path, chrono::Utc::now(), services) {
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
    let limits =
        pg_spawnd::batch_steps_cli::review_limits(crate::round_progress::MAX_ROUNDS).ok()?;
    Runner::resume(inputs, limits, steps).ok()?.terminal()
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
            && chain_record::owned(state, run, false).contains_key(Admission::FILE)
    }))
}

/// Reconcile a local admission, renewing only its launch-owned epochs under their holder.
pub(super) fn maintain(
    state: &Path,
    run: &str,
    path: &Path,
    now: chrono::DateTime<chrono::Utc>,
    services: impl FnOnce(&Receipt<Admission>) -> Services,
) -> Result<(), String> {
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
    let record = match pg_spawnd::record_file::read_json(path) {
        Ok(record) => Some(record),
        Err(pg_spawnd::record_file::ReadError::Missing) if _registration.is_some() => None,
        Err(pg_spawnd::record_file::ReadError::Missing) => return Ok(()),
        Err(pg_spawnd::record_file::ReadError::Invalid) => {
            return Err("writer record unreadable".into())
        }
    };
    if let Some(record) = &record {
        let placed = record["host"].as_str().unwrap_or_default();
        let same_host = admission.detail.computer == placed
            || crate::worker_liveness::registry().is_ok_and(|registry| {
                registry
                    .resolve(placed)
                    .is_some_and(|entry| entry.id == admission.detail.computer)
            });
        if pg_worker_core::run::review_signal::is_origin_copy(record) || !same_host {
            return Ok(());
        }
    }
    let service = services(&admission);
    let queue =
        chain_record::read::<LandingQueue>(state, run).map_err(|error| error.to_string())?;
    let landing = chain_record::read::<Landing>(state, run).map_err(|error| error.to_string())?;
    let journal = step_journal(path)?;
    let before_first_step = not_started(&journal);
    let writer = writer_state(
        path,
        record.as_ref(),
        &journal,
        before_first_step,
        &admission,
    );
    if let Some(reason) = release_reason(writer, &admission, landing.as_ref(), queue.as_ref(), now)
    {
        release(state, admission, &service, reason, now, None)?;
        if matches!(reason, INTERRUPTION_EXPIRED | LANDING_EXPIRED) {
            eprintln!("batch claim alarm for {run}: {reason}");
        }
        return Ok(());
    }
    let grants = admitted_grants(&admission)?;
    let may_renew = may_manage(&admission.detail, &service, None)?;
    let (owned, borrowed): (Vec<_>, Vec<_>) = grants
        .into_iter()
        .partition(|grant| may_renew && owns_epoch(&admission.detail, &grant.key));
    let live = if owned.is_empty() {
        Vec::new()
    } else {
        let items: Vec<_> = owned.iter().map(|grant| grant.key.clone()).collect();
        service.renewed_grants(&items, &owned)?
    };
    let ended = live.len() < owned.len()
        || match service.confirm(&admission.detail.claimant, &borrowed) {
            Ok(()) => false,
            Err(ClaimCheck::Ended(_)) => true,
            Err(error) => return Err(error.reason()),
        };
    if ended {
        for grant in live {
            service.release(grant, None)?;
        }
        save_release(state, admission, KEEPER_CLAIM_ENDED, now)?;
    }
    Ok(())
}

/// Fence release against a concurrent abort or maintenance pass.
fn maintenance_lock(state: &Path, run: &str) -> Result<Option<lockfile::LockGuard>, String> {
    let directory = run_dir(state, run).map_err(|error| error.to_string())?;
    lockfile::try_lock(&directory.join("batch-claim-maintenance.lock"))
        .map_err(|error| error.to_string())
}

/// A subprocess creation failure ends an admission even before maintenance sees the run.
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
    let service = launch_claim::services(
        admission.common.repository.clone(),
        &admission.common.batch_id,
        admission.detail.base_commit.clone(),
        run,
        state.into(),
    );
    release(
        state,
        admission,
        &service,
        reason,
        chrono::Utc::now(),
        Some(deadline),
    )
}

/// Only an authenticated holder may manage epochs that this launch acquired.
fn may_manage(
    admission: &Admission,
    service: &Services,
    deadline: Option<Instant>,
) -> Result<bool, String> {
    Ok(admission
        .launch_claimed
        .as_ref()
        .is_some_and(|keys| !keys.is_empty())
        && service.principal(deadline)? == admission.claimant)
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

/// A rollback can release an epoch only when admission recorded that the launch acquired it.
fn owns_epoch(admission: &Admission, key: &str) -> bool {
    admission
        .launch_claimed
        .as_ref()
        .is_some_and(|keys| keys.contains(key))
}

/// Release the recorded epochs and persist the terminal disposition before another pass.
fn release(
    state: &Path,
    admission: Receipt<Admission>,
    service: &Services,
    reason: &str,
    now: chrono::DateTime<chrono::Utc>,
    deadline: Option<Instant>,
) -> Result<(), String> {
    if may_manage(&admission.detail, service, deadline)? {
        for grant in admitted_grants(&admission)?
            .iter()
            .filter(|grant| owns_epoch(&admission.detail, &grant.key))
        {
            service.release(grant, deadline)?;
        }
    }
    save_release(state, admission, reason, now)
}

/// Retire the local admission after releasing its grants or abandoning an unaccepted handoff.
fn save_release(
    state: &Path,
    mut admission: Receipt<Admission>,
    reason: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    admission.common.state = "released".into();
    admission.common.reason = Some(reason.into());
    admission.common.time = now;
    admission.common.attempt += 1;
    chain_record::write(state, &admission).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    /// Run maintenance twice after a terminal disposition and count the actual Keeper requests.
    fn maintain_renews_resumable_runs_and_releases_ended_runs_once() {
        exercise_maintenance(None);
    }

    #[test]
    /// A supervisor that refused before saving a PID leaves borrowed epochs alone.
    fn refused_before_pid_keeps_borrowed_claim() {
        exercise_maintenance(Some("borrowed-refused-before-pid"));
    }

    #[test]
    /// A recorded PID is insufficient to consume a caller's epoch handoff.
    fn exit_after_pid_before_first_step_keeps_borrowed_claim() {
        exercise_maintenance(Some("borrowed-exit-after-pid"));
    }

    #[test]
    /// A writer that failed after saving a step leaves caller-provided epochs alone.
    fn failure_after_first_step_keeps_borrowed_claim() {
        exercise_maintenance(Some("borrowed-failed-after-step"));
    }

    /// Drive maintenance through the saved state and Keeper calls for each selected case.
    fn exercise_maintenance(selected: Option<&str>) {
        let now = chrono::Utc::now();
        for (case, status, head, handoff, queue, interrupted, release) in [
            ("live", "running", false, false, None, false, false),
            ("keeper-closed", "running", false, false, None, false, true),
            (
                "keeper-closed-borrowed",
                "running",
                false,
                false,
                None,
                false,
                true,
            ),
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
            ("expired", "orphaned", false, false, None, true, true),
            ("registration-failed", "", false, false, None, false, true),
            (
                "borrowed-registration-failed",
                "",
                false,
                false,
                None,
                false,
                true,
            ),
            (
                "borrowed-supervisor-exited",
                "failed",
                false,
                false,
                None,
                false,
                true,
            ),
            (
                "borrowed-start-failed",
                "failed",
                false,
                false,
                None,
                false,
                true,
            ),
            (
                "borrowed-refused-before-pid",
                "refused",
                false,
                false,
                None,
                false,
                true,
            ),
            (
                "borrowed-exit-after-pid",
                "failed",
                false,
                false,
                None,
                false,
                true,
            ),
            (
                "borrowed-failed-after-step",
                "failed",
                false,
                false,
                None,
                false,
                true,
            ),
            (
                "borrowed-cancelled-after-step",
                "cancelled",
                false,
                false,
                None,
                false,
                true,
            ),
        ] {
            let added = matches!(
                case,
                "borrowed-refused-before-pid"
                    | "borrowed-exit-after-pid"
                    | "borrowed-failed-after-step"
            );
            if selected.map_or(added, |selected| selected != case) {
                continue;
            }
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
                    launch_claimed: Some(if case.starts_with("borrowed-") {
                        Default::default()
                    } else {
                        ["demo:ONE".into()].into()
                    }),
                    claimant: "fixture".into(),
                    epochs: [("demo:ONE".into(), 7)].into(),
                    computer: "fixture".into(),
                    branch: "refs/heads/lane/fixture".into(),
                    base_commit: base.clone(),
                    reserved_head: None,
                },
            };
            if matches!(case, "keeper-closed" | "keeper-closed-borrowed") {
                admission.common.items.push(chain_record::Item {
                    key: "demo:TWO".into(),
                    revision: "r2".into(),
                });
                admission.detail.epochs.insert("demo:TWO".into(), 8);
                if case == "keeper-closed" {
                    admission
                        .detail
                        .launch_claimed
                        .as_mut()
                        .unwrap()
                        .insert("demo:TWO".into());
                }
            }
            chain_record::write(state, &admission).unwrap();
            if !status.is_empty() {
                let reason = if case == "borrowed-start-failed" {
                    crate::lane_admit::START_FAILED
                } else {
                    case
                };
                fs::write(&path, json!({"run_id":run, "status":status, "host":"fixture", "run_kind":"native-codex",
                    "started":started.timestamp(), "reason":reason, "exit_code": matches!(case, "signalled" | "borrowed-exit-after-pid").then_some(-9), "pid": (status == "running" || case == "borrowed-exit-after-pid").then_some(std::process::id()),
                    "ended": (status != "running").then_some(now.timestamp()),
                    "final_head":if head { "2".repeat(40) } else { base.clone() },
                }).to_string()).unwrap();
            }
            if interrupted
                || matches!(
                    case,
                    "keeper-closed-borrowed"
                        | "merged"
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
                        | "borrowed-failed-after-step"
                        | "borrowed-cancelled-after-step"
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
                "keeper-closed-borrowed" => {
                    r#"printf '%s\n' '{"results":[{"key":"demo:ONE","error":"locked"}]}'; exit 2"#
                }
                "keeper-gone" => {
                    r#"printf '%s\n' '{"results":[{"key":"demo:ONE","error":"epoch_stale"}]}'; exit 2"#
                }
                "keeper-offline" => "exit 5",
                _ => {
                    r#"printf '%s\n' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}'"#
                }
            };
            pg_worker_core::executable_test_support::write_private_executable(
                state.join("pg"),
                format!(
                    r#"#!/bin/sh
printf '%s\n' "$1" >> calls
case "$1" in
whoami) printf '%s\n' '{{"name":"fixture"}}';;
release)
    case "$3:$PG_EPOCH" in
        demo:ONE:7) printf '%s\n' '{{}}';;
        demo:TWO:8)
            grep -q '"state":"admitted"' runs/run-fixture/chain/admission.json || exit 98
            printf '%s\n' '{{}}';;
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
                if case.starts_with("borrowed-") {
                    assert_eq!(
                        calls.unwrap_err().kind(),
                        std::io::ErrorKind::NotFound,
                        "{case}"
                    );
                } else if matches!(
                    case,
                    "keeper-closed" | "keeper-closed-borrowed" | "keeper-gone"
                ) {
                    let expected = if case == "keeper-closed" {
                        "whoami\nheartbeat-batch\nrelease\n"
                    } else {
                        "whoami\nheartbeat-batch\n"
                    };
                    assert_eq!(calls.unwrap(), expected, "{case}");
                    assert_eq!(saved.common.reason.as_deref(), Some(KEEPER_CLAIM_ENDED));
                    assert_eq!(saved.common.attempt, 2);
                } else {
                    assert_eq!(calls.unwrap(), "whoami\nrelease\n", "{case}");
                }
                if case == "landing-expired" {
                    assert_eq!(saved.common.reason.as_deref(), Some(LANDING_EXPIRED));
                }
            } else {
                assert_eq!(saved, admission, "{case}");
                assert_eq!(
                    calls.unwrap(),
                    "whoami\nheartbeat-batch\nwhoami\nheartbeat-batch\n",
                    "{case}"
                );
            }
        }
    }
}
