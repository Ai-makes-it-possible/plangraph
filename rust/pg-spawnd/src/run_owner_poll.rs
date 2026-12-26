//! Daemon-owned fleet polling with a bounded standalone reader when serve is absent.
use super::{settled, valid_label, Snapshot, View, QUERY_BUDGET};
use crate::{adapter::Adapter, records};
use pg_worker_core::{
    lockfile::{lock_for, try_lock, LockGuard},
    run::{
        lifecycle,
        record_io::{atomic_write_private, ensure_private_dir},
        review_signal::is_origin_copy,
    },
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(5);
const FRESH_SECONDS: i64 = 45;

pub(crate) struct Poller {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Poller {
    /// Hold the projection owner's lock for the lifetime of the serving daemon.
    pub(crate) fn start(state: &Path) -> Option<Self> {
        let directory = configured(state)?;
        let guard = lock(&directory)
            .map_err(|error| eprintln!("owner projection alarm: {error}"))
            .ok()??;
        let state = state.to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = thread::spawn(move || {
            let _guard = guard;
            let mut initial = true;
            while !stopping.load(Ordering::Acquire) {
                let view = collect(&state, &directory, QUERY_BUDGET, true);
                if initial && !view.current.is_empty() {
                    settle_mirrors(&state, &view);
                    initial = false;
                }
                thread::park_timeout(INTERVAL);
            }
        });
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

impl View {
    /// Serving states read the daemon's projection. A standalone CLI can advance its own cursor.
    pub(crate) fn refresh(state: &Path, budget: Duration) -> Self {
        let Some(directory) = configured(state) else {
            return Self::default();
        };
        if !budget.is_zero() {
            match lock(&directory) {
                Ok(Some(_guard)) => return collect(state, &directory, budget, false),
                Ok(None) => {}
                Err(error) => {
                    return Self::from_snapshot(Snapshot {
                        error: Some(format!("owner projection lock: {error}")),
                        ..Snapshot::default()
                    })
                }
            }
        }
        Self::from_snapshot(load(&directory))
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
fn load(dir: &Path) -> Snapshot {
    Snapshot::load(&dir.join("owner-projection.json")).unwrap_or_else(|error| Snapshot {
        error: Some(format!("owner projection unreadable: {error}")),
        ..Snapshot::default()
    })
}

/// Pull ordered pages and publish progress even when the next page misses this tick's deadline.
fn collect(state: &Path, directory: &Path, budget: Duration, daemon: bool) -> View {
    let mut snapshot = load(directory);
    let started = Instant::now();
    let mut rejected = BTreeSet::new();
    let mut changed = false;
    loop {
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        let was_healthy = snapshot.error.is_none();
        let more = match query(state, &snapshot, remaining) {
            Ok(output) => {
                snapshot.error = None;
                let (pending, advanced) =
                    apply(state, &mut snapshot, &output, &mut rejected, daemon);
                changed |= advanced;
                pending
            }
            Err(error) => {
                // A later question that runs out of budget cannot erase a host that already
                // reached its watermark in this pass.
                if started.elapsed() < budget || !changed {
                    for owner in snapshot.hosts.values_mut() {
                        owner.current_at = None;
                    }
                }
                if daemon && (was_healthy || snapshot.error.as_deref() != Some(&error)) {
                    eprintln!("owner projection alarm: {error}");
                }
                snapshot.error = Some(error);
                false
            }
        };
        let path = directory.join("owner-projection.json");
        let published = (|| {
            let _guard = lock_for(
                &directory.join("owner-projection.lock"),
                Duration::from_millis(250),
            )
            .map_err(io::Error::other)?;
            atomic_write_private(&path, &serde_json::to_vec(&snapshot)?)
        })();
        if let Err(error) = published {
            let detail = format!("owner projection could not be saved: {error}");
            eprintln!("owner projection alarm: {detail}");
            snapshot.error = Some(detail);
            break;
        }
        if !more {
            break;
        }
    }
    let view = View::from_snapshot(snapshot);
    if daemon && changed && !view.current.is_empty() {
        settle_mirrors(state, &view);
    }
    view
}

/// Settle local copies against the observations verified by this poll.
fn settle_mirrors(state: &Path, view: &View) {
    for path in records::run_record_paths(state) {
        if let Ok(record) = records::read_record_file(&path) {
            if is_origin_copy(&record) {
                settle(state, &path, &record, &view.project(record.clone()));
            }
        }
    }
}

/// Ask the trusted adapter with a budget and surface its actual top-level refusal.
fn query(
    state: &Path,
    snapshot: &Snapshot,
    budget: Duration,
) -> Result<serde_json::Map<String, Value>, String> {
    let cursors: BTreeMap<_, _> = snapshot
        .hosts
        .iter()
        .map(|(host, owner)| (host, owner.cursor))
        .collect();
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

/// Record freshness per host. A failed host cannot remove another host's current watermark.
fn apply(
    state: &Path,
    snapshot: &mut Snapshot,
    hosts: &serde_json::Map<String, Value>,
    rejected: &mut BTreeSet<String>,
    daemon: bool,
) -> (bool, bool) {
    let now = chrono::Utc::now().timestamp();
    let mut more = false;
    let mut changed = false;
    snapshot.hosts.retain(|host, _| hosts.contains_key(host));
    for (host, page) in hosts.iter().filter(|(host, _)| valid_label(host)) {
        let owner = snapshot.hosts.entry(host.clone()).or_default();
        if rejected.contains(host) {
            continue;
        }
        let old = owner.cursor;
        let pending = owner.apply(page, |seq| {
            eprintln!("owner projection alarm: {host} malformed lifecycle row {seq} skipped");
        });
        let was_current = owner.current_at.is_some();
        owner.current_at = (pending == Some(false)).then_some(now);
        match pending {
            Some(pending) => {
                more |= pending;
                changed |= old != owner.cursor || !was_current && !pending;
                if daemon {
                    import_chain(state, host, page);
                }
            }
            None => {
                rejected.insert(host.clone());
                if daemon {
                    eprintln!(
                        "owner projection alarm: {host} did not return a contiguous lifecycle page"
                    );
                }
            }
        }
    }
    (more, changed)
}

/// Accept writer files from the receipt's bound owner and queue files from the configured controller.
fn import_chain(state: &Path, host: &str, page: &Value) {
    use pg_worker_core::run::{
        chain_record,
        record::{run_dir, valid_run_id},
    };
    for row in page["rows"].as_array().into_iter().flatten() {
        let Some(files) = row["chain"].as_object() else {
            continue;
        };
        let Some(run) = row["run_id"].as_str().filter(|id| valid_run_id(id)) else {
            continue;
        };
        let Ok(dir) = run_dir(state, run) else {
            continue;
        };
        let Ok(local) = records::read_record_file(&dir.join("record.json")) else {
            continue;
        };
        let controller = is_origin_copy(row);
        let authorised = if controller {
            !is_origin_copy(&local)
                && row["host"].is_string()
                && row["host"] == local["host"]
                && is_controller(host)
        } else {
            is_origin_copy(&local)
                && super::same_generation(row, &local)
                && !super::older(row, &local)
                && super::owner_label(&local, &BTreeSet::from([host.into()])).is_some()
        };
        if authorised {
            for (file, data) in files {
                if let Err(error) = chain_record::import(state, run, host, file, data, controller) {
                    eprintln!("owner projection alarm: {host} chain record {run}: {error}");
                }
            }
        }
    }
}

/// Queue and outcome evidence comes from the unique configured orchestration computer.
fn is_controller(host: &str) -> bool {
    crate::worker_liveness::registry().is_ok_and(|registry| {
        let mut controllers = registry
            .hosts
            .iter()
            .filter(|entry| entry.orchestration_only);
        controllers.next().is_some_and(|controller| {
            controllers.next().is_none()
                && registry
                    .resolve(host)
                    .is_some_and(|entry| entry.id == controller.id)
        })
    })
}

/// Settle a mirror only when a fresh, bound observation supplies a terminal outcome.
pub(super) fn settle(state: &Path, path: &Path, before: &Value, after: &Value) {
    if is_origin_copy(before)
        && after != before
        && after["owner_freshness"] == "current"
        && settled(after)
    {
        if let Err(error) = lifecycle::publish_recovered(state, path, before, after) {
            eprintln!(
                "owner projection alarm: could not settle {}: {error}",
                before["run_id"]
            );
        }
    }
}

#[cfg(all(test, unix))]
#[path = "run_owner_poll_tests.rs"]
mod tests;
