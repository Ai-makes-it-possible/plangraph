//! Daemon-owned fleet polling with a bounded standalone reader when serve is absent.
use super::{settled, valid_label, Snapshot, View, QUERY_BUDGET};
use crate::{adapter::Adapter, records};
use pg_worker_core::{
    lockfile::{try_lock, LockGuard},
    run::{lifecycle, record_io::ensure_private_dir, review_signal::is_origin_copy},
};
use serde_json::{json, Value};
#[cfg(all(test, unix))]
use std::collections::BTreeSet;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[path = "run_owner_poll/chain_recovery.rs"]
mod chain_recovery;
#[cfg(all(test, unix))]
use chain_recovery::apply;
use chain_recovery::collect_with_query;

const INTERVAL: Duration = Duration::from_secs(5);
const IDLE_INTERVAL: Duration = Duration::from_secs(25);
const FRESH_SECONDS: i64 = 45;
const DAEMON_PROJECTION: &str = "owner-projection.json";
const READER_PROJECTION: &str = "owner-reader-projection.json";
static POLL_THREADS: Mutex<BTreeMap<PathBuf, thread::Thread>> = Mutex::new(BTreeMap::new());

pub(crate) struct Poller {
    state: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Poller {
    /// Hold the projection owner's lock for the lifetime of the serving daemon.
    pub(crate) fn start(state: &Path) -> Option<Self> {
        if !crate::doctor_sources::inventory_path().is_file() {
            return None;
        }
        let state_dir = state.to_path_buf();
        let state = state_dir.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = thread::spawn(move || {
            while !state.is_dir() {
                if stopping.load(Ordering::Acquire) {
                    return;
                }
                thread::park_timeout(INTERVAL);
            }
            let Some(directory) = configured(&state) else {
                return;
            };
            let _guard = loop {
                if stopping.load(Ordering::Acquire) {
                    return;
                }
                match lock(&directory) {
                    Ok(Some(guard)) => break guard,
                    Ok(None) => thread::park_timeout(Duration::from_millis(100)),
                    Err(error) => {
                        eprintln!("owner projection alarm: {error}");
                        thread::park_timeout(INTERVAL);
                    }
                }
            };
            while !stopping.load(Ordering::Acquire) {
                let started = Instant::now();
                let mut local_open = false;
                let view = collect(&state, &directory, QUERY_BUDGET, true, |view, budget| {
                    local_open = settle_mirrors(&state, view, budget);
                });
                let extra = started.elapsed().saturating_sub(QUERY_BUDGET);
                thread::park_timeout(poll_interval(local_open, &view).saturating_sub(extra));
            }
        });
        POLL_THREADS
            .lock()
            .expect("owner poll thread registry")
            .insert(state_dir.clone(), thread.thread().clone());
        Some(Self {
            state: state_dir,
            stop,
            thread: Some(thread),
        })
    }
}

/// Keep polling promptly while a local or projected run is open.
fn poll_interval(local_open: bool, view: &View) -> Duration {
    let remote_open = view
        .snapshot
        .hosts
        .values()
        .any(|owner| owner.runs.values().any(|row| !settled(row)));
    if local_open || remote_open {
        INTERVAL
    } else {
        IDLE_INTERVAL
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let mut threads = POLL_THREADS.lock().expect("owner poll thread registry");
            if threads
                .get(&self.state)
                .is_some_and(|owner| owner.id() == thread.thread().id())
            {
                threads.remove(&self.state);
            }
            drop(threads);
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

/// Wake the in-process owner when a bounded run wait needs a newer page.
pub(super) fn request_refresh(state: &Path) {
    if let Some(thread) = POLL_THREADS
        .lock()
        .expect("owner poll thread registry")
        .get(state)
    {
        thread.unpark();
    }
}

impl View {
    /// Serving states read the daemon's projection. A standalone CLI advances its own cursor.
    pub(crate) fn refresh(state: &Path, budget: Duration) -> Self {
        let Some(directory) = configured(state) else {
            return Self::default();
        };
        if !budget.is_zero() {
            match lock(&directory) {
                Ok(Some(_guard)) => return collect(state, &directory, budget, false, |_, _| {}),
                Ok(None) => {}
                Err(error) => {
                    return Self::from_snapshot(Snapshot {
                        error: Some(format!("owner projection lock: {error}")),
                        ..Snapshot::default()
                    })
                }
            }
        }
        let daemon = directory.join(DAEMON_PROJECTION);
        let reader = directory.join(READER_PROJECTION);
        let projection = if daemon.is_file() { daemon } else { reader };
        Self::from_snapshot(load(&projection))
    }

    /// An empty successful page is evidence that the host reached its current watermark.
    fn from_snapshot(snapshot: Snapshot) -> Self {
        let now = chrono::Utc::now().timestamp();
        let known = snapshot
            .hosts
            .keys()
            .filter(|host| valid_label(host))
            .cloned()
            .collect();
        let current = snapshot
            .hosts
            .iter()
            .filter(|(host, owner)| {
                valid_label(host)
                    && owner
                        .current_at
                        .is_some_and(|at| (0..=FRESH_SECONDS).contains(&now.saturating_sub(at)))
            })
            .map(|(host, _)| host.clone())
            .collect();
        Self {
            snapshot,
            known,
            current,
        }
    }
}

/// Follow the same inventory switch as the adapter. A machine without one has local data only.
fn configured(state: &Path) -> Option<PathBuf> {
    if !state.is_dir() || !crate::doctor_sources::inventory_path().is_file() {
        return None;
    }
    let dir = state.join("run-lifecycle");
    if let Err(error) = ensure_private_dir(&dir) {
        eprintln!("owner projection alarm: {error}");
        return None;
    }
    Some(dir)
}

/// Serialize the poller and standalone refreshers across processes.
fn lock(dir: &Path) -> Result<Option<LockGuard>, pg_worker_core::lockfile::LockError> {
    try_lock(&dir.join("owner-poller.lock"))
}

/// Read the last published cursor set, surfacing a malformed projection as an alarm.
fn load(path: &Path) -> Snapshot {
    Snapshot::load(path).unwrap_or_else(|error| Snapshot {
        error: Some(format!("owner projection unreadable: {error}")),
        ..Snapshot::default()
    })
}

/// Pull adapter pages through the shared daemon and standalone collection path.
fn collect(
    state: &Path,
    directory: &Path,
    budget: Duration,
    daemon: bool,
    settle: impl FnOnce(&View, Duration),
) -> View {
    collect_with_query(
        state,
        directory,
        budget,
        daemon,
        settle,
        |cursors, remaining| query(state, cursors, remaining),
    )
}

/// Settle local copies and check whether any local record still needs polling.
fn settle_mirrors(state: &Path, view: &View, budget: Duration) -> bool {
    let started = Instant::now();
    let mut open = false;
    for path in records::run_record_paths(state) {
        let remaining = budget.saturating_sub(started.elapsed());
        if let Ok(record) = records::read_record_file(&path) {
            let row = if !remaining.is_zero() && is_origin_copy(&record) {
                settle(
                    state,
                    &path,
                    &record,
                    view.project(record.clone()),
                    remaining,
                )
            } else {
                record
            };
            open |= !settled(&row);
        }
        if open && remaining.is_zero() {
            break;
        }
    }
    open
}

/// Ask the trusted adapter with a budget and surface its actual top-level refusal.
fn query(
    state: &Path,
    cursors: &BTreeMap<String, u64>,
    budget: Duration,
) -> Result<serde_json::Map<String, Value>, String> {
    let request = json!({"hosts":cursors}).to_string();
    let (code, bytes, diagnostic) = Adapter(state)
        .run(&["runs".into(), "--changed-since".into(), request], budget)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    if code != 0 {
        return Err(format!("owner query failed (exit {code}): {diagnostic}"));
    }
    let mut output: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid owner response: {error}"))?;
    match output["hosts"].take() {
        Value::Object(hosts) => Ok(hosts),
        _ => Err("missing owner pages".into()),
    }
}

/// Publish a remote end only with its terminal receipt, using the ordinary result transport.
pub(super) fn settle(
    state: &Path,
    path: &Path,
    before: &Value,
    mut after: Value,
    budget: Duration,
) -> Value {
    if !is_origin_copy(before) || after["owner_freshness"] != "current" || !settled(&after) {
        return after;
    }
    let publish = |prior, next| {
        if let Err(error) = lifecycle::publish_recovered(state, path, prior, next) {
            eprintln!(
                "owner projection alarm: could not settle {}: {error}",
                before["run_id"]
            );
            return false;
        }
        true
    };
    // Older dispatcher rows carried only the overflow flag. Their route has no full
    // receipt binding, so their validated owner journal row supplies the terminal fields.
    if !records::has_remote_receipt(before)
        || (before["origin_receipt"] != true
            && before["run_kind"] != "native-codex"
            && !before["placed_checkout"].is_string())
    {
        after
            .as_object_mut()
            .expect("owner projection is an object")
            .remove("receipt_outstanding");
        if after != *before {
            publish(before, &after);
        }
        return after;
    }
    if settled(before)
        && ["status", "started", "ended", "exit_code"]
            .iter()
            .all(|key| before[*key] == after[*key])
        && (before["receipt_complete"] == true || before["owner_freshness"].is_null())
    {
        return before.clone();
    }
    let observed = after.clone();
    let fields = after
        .as_object_mut()
        .expect("owner projection is an object");
    fields.remove("ended");
    fields.remove("receipt_complete");
    fields.insert("receipt_outstanding".into(), json!(true));
    if after != *before && !publish(before, &after) || budget.is_zero() {
        return after;
    }
    let Ok(mut receipt) =
        crate::placement::owner_control_with_budget(state, &after, "result", budget)
    else {
        return after;
    };
    if !settled(&receipt)
        || !super::same_generation(&receipt, &observed)
        || ["host", "role", "status", "started", "ended", "exit_code"]
            .iter()
            .any(|key| receipt[*key] != observed[*key])
        || !receipt["remote_query_error"].is_null()
    {
        return after;
    }
    let Ok(saved) = records::read_record_file(path) else {
        return after;
    };
    // The result adapter can save the full receipt and synchronize its review seat itself.
    if saved == after || saved == receipt {
        let fields = receipt.as_object_mut().expect("owner receipt is an object");
        fields.remove("receipt_outstanding");
        fields.insert("owner_freshness".into(), json!("current"));
        fields.insert("receipt_complete".into(), json!(true));
        if publish(&saved, &receipt) {
            return receipt;
        }
    }
    saved
}

#[cfg(all(test, unix))]
#[path = "run_owner_poll_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "run_owner_poll/recovery_tests.rs"]
mod recovery_tests;
