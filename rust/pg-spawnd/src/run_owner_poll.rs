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
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(5);
const FRESH_SECONDS: i64 = 45;
const DAEMON_PROJECTION: &str = "owner-projection.json";
const READER_PROJECTION: &str = "owner-reader-projection.json";
const IMPORTS_VERSION: u32 = 1;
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
                let view = collect(&state, &directory, QUERY_BUDGET, true);
                settle_mirrors(
                    &state,
                    &view,
                    QUERY_BUDGET.saturating_sub(started.elapsed()),
                );
                thread::park_timeout(INTERVAL);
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

/// Pull ordered pages and publish progress even when the next page misses this tick's deadline.
fn collect(state: &Path, directory: &Path, budget: Duration, daemon: bool) -> View {
    let path = directory.join(if daemon {
        DAEMON_PROJECTION
    } else {
        READER_PROJECTION
    });
    let mut snapshot = load(&path);
    if daemon && snapshot.imports_version != IMPORTS_VERSION {
        // Older cursors may have passed release notices while a peer was already upgraded.
        snapshot.hosts.clear();
        snapshot.imports_version = IMPORTS_VERSION;
    }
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
    View::from_snapshot(snapshot)
}

/// Settle local copies against the observations verified by this poll.
fn settle_mirrors(state: &Path, view: &View, budget: Duration) {
    let started = Instant::now();
    for path in records::run_record_paths(state) {
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        if let Ok(record) = records::read_record_file(&path) {
            if is_origin_copy(&record) {
                settle(
                    state,
                    &path,
                    &record,
                    view.project(record.clone()),
                    remaining,
                );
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
        let imported = if daemon && owner.checked_page(page).is_some() {
            import_chain(state, host, page, crate::worker_liveness::registry)
        } else {
            Ok(())
        };
        if let Err(error) = imported {
            eprintln!("owner projection alarm: {host} chain import: {error}");
            rejected.insert(host.clone());
            owner.current_at = None;
            continue;
        }
        let pending = owner.apply(page, |seq| {
            eprintln!("owner projection alarm: {host} malformed lifecycle row {seq} skipped");
        });
        let was_current = owner.current_at.is_some();
        match pending {
            Some(pending) => {
                owner.current_at = (!pending).then_some(now);
                more |= pending;
                changed |= old != owner.cursor || !was_current && !pending;
            }
            None => {
                owner.current_at = None;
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

/// Import writer-owned steps, controller results and release notices from their authenticated pages.
fn import_chain(
    state: &Path,
    host: &str,
    page: &Value,
    registry: impl FnOnce() -> Result<pg_worker_core::hosts::HostRegistry, String>,
) -> Result<(), String> {
    use pg_worker_core::run::{
        chain_record::{self, Install, Step},
        record::{run_dir, valid_run_id},
    };
    let mut load_registry = Some(registry);
    let mut registry = None;
    for row in page["rows"].as_array().into_iter().flatten() {
        let Some(files) = row["chain"].as_object() else {
            continue;
        };
        let Some(run) = row["run_id"].as_str().filter(|id| valid_run_id(id)) else {
            continue;
        };
        if let Some(file) = row["chain_step"].as_str() {
            if let Some(data) = files.get(file) {
                if let Some(load) = load_registry.take() {
                    registry = Some(load()?);
                }
                import_release_step(
                    state,
                    registry.as_ref().expect("loaded registry"),
                    host,
                    run,
                    file,
                    data,
                )
                .map_err(|error| format!("{run} {file}: {error}"))?;
            }
            continue;
        }
        let Ok(dir) = run_dir(state, run) else {
            continue;
        };
        let local = match pg_spawnd::record_file::read_json(&dir.join("record.json")) {
            Ok(local) => local,
            Err(pg_spawnd::record_file::ReadError::Missing) => continue,
            Err(pg_spawnd::record_file::ReadError::Invalid) => {
                return Err(format!("{run}: unreadable local run record"));
            }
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
            for (file, data) in files.iter().filter(|(file, _)| *file != Install::FILE) {
                chain_record::import(state, run, host, file, data, controller)
                    .map_err(|error| format!("{run} {file}: {error}"))?;
            }
        }
    }
    Ok(())
}

/// Carry a controller landing to any installer, and an installer's own watch back.
fn import_release_step(
    state: &Path,
    registry: &pg_worker_core::hosts::HostRegistry,
    source: &str,
    run: &str,
    file: &str,
    data: &Value,
) -> Result<(), String> {
    use pg_worker_core::run::chain_record::{self, Install, LandingQueue, Step};
    let source = registry.resolve(source).ok_or("unknown receipt source")?;
    let local = registry.self_host();
    if source.id == local.id {
        return Ok(());
    }
    let Some(controller) = sole_controller(registry) else {
        return Err("no unique orchestration computer".into());
    };
    let from_controller = source.id == controller;
    match file {
        LandingQueue::FILE if from_controller => {}
        Install::FILE if local.id == controller => {
            if chain_record::read::<LandingQueue>(state, run)
                .map_err(|error| error.to_string())?
                .is_none()
            {
                return Ok(());
            }
        }
        LandingQueue::FILE | Install::FILE => return Ok(()),
        _ => return Err("unknown release chain step".into()),
    }
    chain_record::import(state, run, &source.id, file, data, from_controller)
        .map_err(|error| error.to_string())
}

/// Identify the sole configured orchestration computer.
fn sole_controller(registry: &pg_worker_core::hosts::HostRegistry) -> Option<&str> {
    let mut controllers = registry
        .hosts
        .iter()
        .filter(|entry| entry.orchestration_only);
    let controller = controllers.next()?;
    controllers
        .next()
        .is_none()
        .then_some(controller.id.as_str())
}

/// Queue and outcome evidence comes from the unique configured orchestration computer.
fn is_controller(host: &str) -> bool {
    crate::worker_liveness::registry().is_ok_and(|registry| {
        registry
            .resolve(host)
            .is_some_and(|entry| Some(entry.id.as_str()) == sole_controller(&registry))
    })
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
