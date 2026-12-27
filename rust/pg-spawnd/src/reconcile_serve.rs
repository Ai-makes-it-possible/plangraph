//! Daemon-owned startup: durable reconciliation, capability-gated reclaim, serve.
#![cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
#[cfg(windows)]
use crate::reconcile::job as native;
use crate::reconcile::ReconcileError;
use crate::serve::rss::Watch as RssWatch;
#[cfg(any(target_os = "linux", windows))]
#[path = "reconcile_attach_record.rs"]
mod reconcile_attach_record;
#[cfg(target_os = "linux")]
use crate::reconcile_backend::native;
#[cfg(any(target_os = "linux", windows))]
use reconcile_attach_record::attach_record;
#[cfg(windows)]
#[path = "reconcile_watch.rs"]
mod reconcile_watch;
use pg_worker_core::lockfile::LockGuard;
#[cfg(any(target_os = "linux", windows))]
use pg_worker_core::slots;
#[cfg(any(target_os = "linux", windows))]
#[path = "reconcile_slots.rs"]
mod bindings;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
pub(crate) struct Guard {
    rss: Arc<RssWatch>,
    stop: Arc<AtomicBool>,
    watcher: Option<Box<dyn FnOnce() + Send>>,
    thread: Option<std::thread::JoinHandle<()>>,
    // On: released after watcher joins. Off/shadow deliberately have no owner lock.
    _owner: Option<LockGuard>,
    _owner_projection: Option<crate::run_owner_client::Poller>,
    #[cfg(target_os = "linux")]
    _claim_watch: Option<crate::native_writer_host::ClaimWatch>,
}
impl Guard {
    /// Keep the reconciliation owner and its shared RSS admission gate alive.
    pub(crate) fn new(rss: Arc<RssWatch>) -> Self {
        Self {
            rss,
            stop: Arc::new(AtomicBool::new(false)),
            watcher: None,
            thread: None,
            _owner: None,
            _owner_projection: None,
            #[cfg(target_os = "linux")]
            _claim_watch: None,
        }
    }

    pub(crate) fn owns_reconciliation(&self) -> bool {
        self._owner.is_some()
    }

    /// Start the adopted-run watcher once the daemon has bound its endpoint.
    fn start_watcher(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            self.thread = Some(std::thread::spawn(watcher));
        }
    }

    /// Start background maintenance after binding. Each watcher waits for state when needed.
    pub(crate) fn start_watchers(&mut self, root: &Path) {
        if !self.owns_reconciliation() {
            crate::records::reconcile_supervisors(root);
        }
        self.start_watcher();
        self._owner_projection = crate::run_owner_client::Poller::start(root);
        #[cfg(target_os = "linux")]
        {
            self._claim_watch = crate::native_writer_host::ClaimWatch::start(root);
        }
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
fn now() -> Result<u64, ReconcileError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .ok_or(ReconcileError::Invalid)
}
#[cfg(any(target_os = "linux", windows))]
fn replay(root: &Path, store: &crate::evidence::EvidenceStore) -> Result<(), ReconcileError> {
    replay_with(root, |value| {
        store
            .backfill(&[value])
            .map(|_| ())
            .map_err(|_| ReconcileError::Io)
    })
}
#[cfg(any(target_os = "linux", windows))]
fn replay_with(
    root: &Path,
    mut backfill: impl FnMut(serde_json::Value) -> Result<(), ReconcileError>,
) -> Result<(), ReconcileError> {
    let runs = root.join("runs");
    if !runs.exists() {
        return Ok(());
    }
    let mut skipped = false;
    for dir in std::fs::read_dir(runs).map_err(|_| ReconcileError::Io)? {
        let Ok(dir) = dir else {
            skipped = true;
            continue;
        };
        let path = dir.path().join("record.json");
        if !path.is_file() {
            continue;
        }
        let Some(dir) = path.parent() else {
            skipped = true;
            continue;
        };
        let Ok(_record_lock) = crate::reconcile_store::lock(dir, &dir.join("record.lock")) else {
            skipped = true;
            continue;
        };
        let Ok(value) = crate::reconcile_store::read(&path) else {
            skipped = true;
            continue;
        };
        if backfill(value).is_err() {
            skipped = true;
            continue;
        }
    }
    if skipped {
        return Err(ReconcileError::Unknown);
    }
    Ok(())
}
/// Finish the startup checks that must succeed before the daemon binds its endpoint.
pub(crate) fn configured(root: &Path, rss: Arc<RssWatch>) -> Result<Guard, String> {
    let mut guard = Guard::new(rss);
    // Keep the merged advisory config/shadow behavior. Only explicit on has
    // mutating startup authority in this rollout; off never enters reclaim.
    if std::env::var("PLANGRAPH_RELIABILITY_RECONCILE").as_deref() != Ok("on") {
        crate::reconcile::configured_startup(root)?;
        #[cfg(any(target_os = "linux", windows))]
        if std::env::var("PLANGRAPH_RELIABILITY_RECONCILE").as_deref() == Ok("shadow") {
            for row in crate::reconcile_store::inventory(root).unwrap_or_else(|error| {
                eprintln!("shadow adoption unavailable: {error}");
                Vec::new()
            }) {
                if crate::reconcile_store::gone(&row.run_id, row.identity.as_ref()).ok()
                    == Some(false)
                    && row
                        .identity
                        .is_some_and(|identity| native::Group::open(&row.run_id, identity).is_ok())
                {
                    eprintln!("would_adopt {} {}", row.run_id, row.attempt);
                }
            }
        }
    } else {
        pg_worker_core::run::record_io::ensure_private_dir(root).map_err(|error| {
            format!("cannot create state directory {}: {error}", root.display())
        })?;
        crate::records::reconcile_supervisors(root);
        guard._owner = Some(
            crate::reconcile_store::lock(root, &root.join("reconcile.owner.lock"))
                .map_err(|e| e.to_string())?,
        );
        start(root, &mut guard).map_err(|e| e.to_string())?;
    }
    Ok(guard)
}
#[cfg(any(target_os = "linux", windows))]
fn start(root: &Path, guard: &mut Guard) -> Result<(), ReconcileError> {
    start_releasing(root, guard, bindings::release_watched)
}

/// Reclaim at startup and prepare the watcher that fences adopted runs through slot release.
#[cfg(any(target_os = "linux", windows))]
fn start_releasing(
    root: &Path,
    guard: &mut Guard,
    mut release: impl FnMut(&Path, &[slots::ActiveSlot]) -> Result<(), ReconcileError> + Send + 'static,
) -> Result<(), ReconcileError> {
    #[cfg(windows)]
    use self::reconcile_watch::{Step, StopPolicy, Watch};
    #[cfg(target_os = "linux")]
    use crate::reconcile_watch::{Step, StopPolicy, Watch};
    #[cfg(target_os = "linux")]
    use native::Group;
    use pg_worker_core::{activity::Limits, run::record::RunRecord};
    let lock_deadline = std::time::Instant::now() + Duration::from_secs(10);
    let _lock = loop {
        match crate::reconcile_store::lock(root, &root.join("reconcile.lock")) {
            Ok(lock) => break lock,
            Err(ReconcileError::Unknown) if std::time::Instant::now() < lock_deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error),
        }
    };
    let rows = crate::reconcile_store::inventory(root)?;
    let table = slots::with_table(root, Duration::from_secs(2), |table| table.clone())
        .map_err(|_| ReconcileError::Io)?;
    // Replay uses daemon-level evidence configuration, never a record's role.
    let store = crate::evidence::EvidenceStore::open(root, crate::evidence::enabled(root, ""))
        .map_err(|_| ReconcileError::Io)?;
    replay(root, &store)?;
    let restart = now()?;
    let horizon = restart
        .checked_add(30 * 24 * 60 * 60 * 1000)
        .ok_or(ReconcileError::Invalid)?;
    let mut watched = Vec::new();
    let mut gone = Vec::new();
    let mut incomplete = false;
    for row in rows {
        if let Some(group) = row.identity.as_ref().and_then(|p| p.group.as_deref()) {
            if native::scope(&row.run_id, group).is_err() {
                continue;
            }
        }
        let role = serde_json::from_value(serde_json::json!(row.role))
            .map_err(|_| ReconcileError::Unknown)?;
        let bindings = bindings::matching_slots(&table, &row, role);
        let mut authority = None;
        let Some(settled) = scan_probe(crate::reconcile_store::orphan_with(
            root,
            &row,
            &mut authority,
        ))?
        else {
            incomplete = true;
            continue;
        };
        if settled {
            gone.extend(bindings);
            continue;
        }
        #[cfg(target_os = "linux")]
        let Some(identity) = row.identity
        else {
            continue;
        };
        #[cfg(windows)]
        let Some(Some(leader)) = authority
        else {
            continue;
        };
        #[cfg(target_os = "linux")]
        let Ok(leader) = Group::open(&row.run_id, identity) else {
            continue;
        };
        let Some((_record_lock, mut record)) = attach_record(root, &row.run_id) else {
            incomplete = true;
            continue;
        };
        #[cfg(windows)]
        let leader = leader.adopt().map_err(|_| ReconcileError::Unknown)?;
        let watch = Watch::new(
            role,
            Limits::default(),
            restart,
            (row.deadline_ms.unwrap_or(horizon).min(horizon), Some(0)),
            StopPolicy {
                grace_ms: 10_000,
                interval_ms: 2_000,
            },
            record.get("first_activity").is_some_and(|v| !v.is_null()),
        );
        if watch.attach(&mut record, row.attempt).is_err() {
            continue;
        }
        watched.push((
            row.run_id,
            row.attempt,
            leader,
            watch,
            pg_worker_core::cpu::Sampler::new(1),
            bindings,
        ));
    }
    // No capability is issued on any earlier error, even after partial progress.
    if incomplete {
        return Err(ReconcileError::Unknown);
    }
    gone.retain(|slot| !watched.iter().any(|(run, ..)| run == &slot.run_id));
    replay(root, &store)?;
    bindings::reclaim_after(root, &gone)?;
    let root = root.to_path_buf();
    let stop = guard.stop.clone();
    let rss = guard.rss.clone();
    guard.watcher = Some(Box::new(move || {
        let mut pending_release = Vec::new();
        let mut release_error_logged = false;
        let mut admission = None;
        while !stop.load(Ordering::Acquire) && (!watched.is_empty() || !pending_release.is_empty())
        {
            if admission.is_none() {
                admission = rss.enter();
            }
            if let (Some(_), Ok(now)) = (&admission, now()) {
                watched.retain_mut(|(run, attempt, child, watch, sampler, bindings)| {
                    if let Some(signal) = sampler.poll(now, &mut || child.cpu()) {
                        watch.cpu(signal);
                    }
                    let dir = root.join("runs").join(&*run);
                    let Ok(_record_lock) =
                        crate::reconcile_store::lock(&dir, &dir.join("record.lock"))
                    else {
                        return true;
                    };
                    let Ok(mut record) = RunRecord::read(&root, run) else {
                        return true;
                    };
                    if let Ok(Step::Ended(_)) =
                        watch.advance(child, &root, &mut record, *attempt, now)
                    {
                        pending_release.append(bindings);
                        false
                    } else {
                        true
                    }
                });
                match release(&root, &pending_release) {
                    Ok(()) => {
                        pending_release.clear();
                        release_error_logged = false;
                    }
                    Err(error) if !release_error_logged => {
                        eprintln!("reconciled slot release deferred: {error}");
                        release_error_logged = true;
                    }
                    Err(_) => {}
                }
            }
            // A terminal record no longer proves the daemon is busy. Keep the
            // restart fence until its slot release and wake have both succeeded.
            if pending_release.is_empty() {
                admission = None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }));
    Ok(())
}
#[cfg(not(any(target_os = "linux", windows)))]
fn start(_: &Path, _: &mut Guard) -> Result<(), ReconcileError> {
    Err(ReconcileError::Unknown)
}
#[cfg(any(target_os = "linux", windows))]
fn scan_probe(result: Result<bool, ReconcileError>) -> Result<Option<bool>, ReconcileError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(_) => Ok(None),
    }
}
#[cfg(all(test, any(target_os = "linux", windows)))]
#[path = "reconcile_serve_tests.rs"]
mod tests;
#[cfg(any(target_os = "linux", windows, test))]
fn start_matches(recorded: Option<u64>, slot: u64) -> bool {
    recorded.is_none_or(|start| start == slot)
}
#[cfg(test)]
#[test]
fn settled_unknown_start_reclaim_key() {
    assert!(start_matches(None, 123));
    assert!(start_matches(Some(123), 123));
    assert!(!start_matches(Some(124), 123));
}
