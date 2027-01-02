//! Replay writer chain evidence once the controller has an admitted origin.
use super::{load, valid_label, Snapshot, View, DAEMON_PROJECTION, READER_PROJECTION};
use crate::run_owner_client::Owner;
use pg_spawnd::record_file::open_record;
use pg_worker_core::{lockfile::lock_for, run::record_io::atomic_write_private};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::{Duration, Instant},
};

#[path = "chain_import.rs"]
mod chain_import;
use chain_import::import_row;

type Cursors = BTreeMap<String, u64>;
type Pages = Map<String, Value>;
type Replay = BTreeMap<String, Window>;

#[derive(Default, Deserialize, Serialize)]
struct Projection {
    #[serde(flatten)]
    snapshot: Snapshot,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    chain_replay: Replay,
    #[serde(default)]
    replay_initialized: bool,
}

/// One finite sweep per host; missed rows become the starting point of the next sweep.
#[derive(Clone, Copy, Deserialize, Serialize)]
struct Window {
    cursor: u64,
    through: Option<u64>,
    missed: Option<u64>,
}

impl Window {
    /// Start immediately before the first unresolved row.
    fn new(first: u64) -> Self {
        Self {
            cursor: first - 1,
            through: None,
            missed: None,
        }
    }

    /// Keep the earliest unresolved row across this sweep and new forward pages.
    fn remember(&mut self, seq: u64) {
        self.missed = Some(self.missed.map_or(seq, |earlier| seq.min(earlier)));
    }
}

impl Projection {
    /// Read the projection together with the replay positions published in the same rename.
    fn load(path: &Path, daemon: bool) -> Self {
        if !daemon {
            return Self {
                snapshot: load(path),
                ..Self::default()
            };
        }
        match open_record(path) {
            Ok(file) => serde_json::from_reader(file).unwrap_or_else(|error| Self {
                snapshot: Snapshot {
                    error: Some(format!("owner projection unreadable: {error}")),
                    ..Snapshot::default()
                },
                ..Self::default()
            }),
            Err(_) => Self {
                snapshot: load(path),
                ..Self::default()
            },
        }
    }
}

/// Publish forward pages and settle receipts before spending a separate budget on replay.
pub(super) fn collect_with_query(
    state: &Path,
    directory: &Path,
    budget: Duration,
    daemon: bool,
    settle: impl FnOnce(&View, Duration),
    mut query: impl FnMut(&Cursors, Duration) -> Result<Pages, String>,
) -> View {
    let path = directory.join(if daemon {
        DAEMON_PROJECTION
    } else {
        READER_PROJECTION
    });
    let mut projection = Projection::load(&path, daemon);
    if daemon && !projection.snapshot.imports_tracked {
        // Reader-era cursors may have skipped files.
        projection.snapshot.hosts.clear();
        projection.chain_replay.clear();
        projection.snapshot.imports_tracked = true;
    }
    if daemon && !projection.replay_initialized {
        // Earlier daemons advanced past missing origins without recording a replay position.
        for (host, owner) in &projection.snapshot.hosts {
            if owner.cursor > 0 {
                projection.chain_replay.insert(host.clone(), Window::new(1));
            }
        }
        projection.replay_initialized = true;
    }
    let deferred: BTreeSet<_> = projection.chain_replay.keys().cloned().collect();
    let started = Instant::now();
    let mut rejected = BTreeSet::new();
    let mut changed = false;
    loop {
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        let snapshot = &mut projection.snapshot;
        let replay = &mut projection.chain_replay;
        let more = match query(&cursors(snapshot), remaining) {
            Ok(output) => {
                snapshot.error = None;
                let (pending, advanced) = apply_pages(
                    state,
                    snapshot,
                    &output,
                    &mut rejected,
                    daemon.then_some(replay),
                );
                changed |= advanced;
                pending
            }
            Err(error) => {
                // A timeout cannot erase a watermark already reached in this poll.
                if started.elapsed() < budget || !changed {
                    for owner in snapshot.hosts.values_mut() {
                        owner.current_at = None;
                    }
                }
                if daemon && snapshot.error.as_deref() != Some(&error) {
                    eprintln!("owner projection alarm: {error}");
                }
                snapshot.error = Some(error);
                false
            }
        };
        if let Err(error) = publish(directory, &path, &projection) {
            let detail = format!("owner projection could not be saved: {error}");
            eprintln!("owner projection alarm: {detail}");
            projection.snapshot.error = Some(detail);
            break;
        }
        if !more {
            break;
        }
    }
    let view = View::from_snapshot(projection.snapshot);
    settle(&view, budget.saturating_sub(started.elapsed()));
    if view.snapshot.error.is_none()
        && !deferred.is_empty()
        && !budget.is_zero()
        && replay_history(
            state,
            &view,
            &mut projection.chain_replay,
            &deferred,
            budget / 3,
            &mut query,
        )
    {
        projection.snapshot = view.snapshot;
        if let Err(error) = publish(directory, &path, &projection) {
            eprintln!("owner projection alarm: replay position could not be saved: {error}");
        }
        return View::from_snapshot(projection.snapshot);
    }
    view
}

/// Build the trusted transport's request from the forward watermarks.
fn cursors(snapshot: &Snapshot) -> Cursors {
    snapshot
        .hosts
        .iter()
        .map(|(host, owner)| (host.clone(), owner.cursor))
        .collect()
}

/// Commit the replay positions in the same projection file as the forward cursors.
fn publish(directory: &Path, path: &Path, projection: &Projection) -> io::Result<()> {
    let _guard = lock_for(
        &directory.join("owner-projection.lock"),
        Duration::from_millis(250),
    )
    .map_err(io::Error::other)?;
    atomic_write_private(path, &serde_json::to_vec(projection)?)
}

/// Replay bounded history after the ordinary poll and settlement have finished.
fn replay_history(
    state: &Path,
    view: &View,
    replay: &mut Replay,
    deferred: &BTreeSet<String>,
    budget: Duration,
    query: &mut impl FnMut(&Cursors, Duration) -> Result<Pages, String>,
) -> bool {
    let deadline = Instant::now() + budget;
    let forward = cursors(&view.snapshot);
    let mut request = forward.clone();
    for host in deferred.intersection(&view.current) {
        if let Some(window) = replay.get(host) {
            let cursor = request.get_mut(host).expect("current host has a cursor");
            if window.cursor < window.through.unwrap_or(*cursor) {
                *cursor = window.cursor;
            }
        }
    }
    if request == forward {
        return false;
    }
    let mut pages = match query(&request, budget) {
        Ok(pages) => pages,
        Err(error) => {
            eprintln!("owner projection alarm: chain replay query: {error}");
            return false;
        }
    };
    pages.retain(|host, _| request.get(host) != forward.get(host));
    // The owner reads current files even on old rows. Require the watermark at
    // that read to match the forward view, using a later query for partial pages.
    let remaining = deadline.saturating_duration_since(Instant::now());
    let confirmation = if !remaining.is_zero() && pages.values().any(|page| page["more"] == true) {
        query(&forward, remaining).unwrap_or_default()
    } else {
        Pages::new()
    };
    let mut progress = false;
    replay.retain(|host, window| {
        let Some(page) = pages.get(host) else {
            return true;
        };
        let owner = &view.snapshot.hosts[host];
        let check = Owner {
            cursor: window.cursor,
            ..Owner::default()
        };
        let Some((rows, next, more)) = check.checked_page(page) else {
            return true;
        };
        let unchanged = if more {
            next < owner.cursor
                && confirmation.get(host).is_some_and(|page| {
                    owner
                        .checked_page(page)
                        .is_some_and(|(rows, _, more)| rows.is_empty() && !more)
                })
        } else {
            next == owner.cursor
        };
        if !unchanged {
            return true;
        }
        let through = *window.through.get_or_insert(owner.cursor);
        for row in rows.iter().take_while(|row| sequence(row) <= through) {
            if Instant::now() >= deadline {
                break;
            }
            let seq = sequence(row);
            match import_row(state, host, row, (owner, &[]), Some(deadline)) {
                Ok(true) => window.remember(seq),
                Ok(false) => {}
                Err(error) => {
                    eprintln!("owner projection alarm: {host} chain replay: {error}");
                    window.remember(seq);
                }
            }
            window.cursor = seq;
            progress = true;
        }
        if window.cursor < through {
            true
        } else if let Some(seq) = window.missed {
            *window = Window::new(seq);
            true
        } else {
            false
        }
    });
    progress
}

/// Track each host's imports and freshness independently of other hosts.
fn apply_pages(
    state: &Path,
    snapshot: &mut Snapshot,
    hosts: &Pages,
    rejected: &mut BTreeSet<String>,
    mut replay: Option<&mut Replay>,
) -> (bool, bool) {
    let now = chrono::Utc::now().timestamp();
    let mut more = false;
    let mut changed = false;
    snapshot.hosts.retain(|host, _| hosts.contains_key(host));
    if let Some(replay) = &mut replay {
        replay.retain(|host, _| hosts.contains_key(host));
    }
    for (host, page) in hosts.iter().filter(|(host, _)| valid_label(host)) {
        let owner = snapshot.hosts.entry(host.clone()).or_default();
        if rejected.contains(host) {
            continue;
        }
        let Some((rows, _, _)) = owner.checked_page(page) else {
            owner.current_at = None;
            rejected.insert(host.clone());
            if replay.is_some() {
                eprintln!(
                    "owner projection alarm: {host} did not return a contiguous lifecycle page"
                );
            }
            continue;
        };
        if let Some(replay) = &mut replay {
            match apply_chain(state, host, owner, rows, replay.get(host).copied()) {
                Ok(Some(window)) => {
                    replay.insert(host.clone(), window);
                }
                Ok(None) => {
                    replay.remove(host);
                }
                Err(error) => {
                    eprintln!("owner projection alarm: {host} chain import: {error}");
                    rejected.insert(host.clone());
                    owner.current_at = None;
                    continue;
                }
            }
        }
        let old = owner.cursor;
        let pending = owner
            .apply(page, |seq| {
                eprintln!("owner projection alarm: {host} malformed lifecycle row {seq} skipped");
            })
            .expect("checked contiguous page");
        let was_current = owner.current_at.is_some();
        owner.current_at = (!pending).then_some(now);
        more |= pending;
        changed |= old != owner.cursor || !was_current && !pending;
    }
    (more, changed)
}

/// Keep a page retryable when an existing origin or chain destination is unreadable.
fn apply_chain(
    state: &Path,
    host: &str,
    owner: &Owner,
    rows: &[Value],
    mut replay: Option<Window>,
) -> Result<Option<Window>, String> {
    for row in rows {
        if import_row(state, host, row, (owner, rows), None)? {
            let seq = sequence(row);
            let window = replay.get_or_insert_with(|| Window::new(seq));
            if window.through.is_some_and(|through| seq > through) {
                window.remember(seq);
            }
        }
    }
    Ok(replay)
}

/// Extract the position only from a previously checked contiguous page.
fn sequence(row: &Value) -> u64 {
    row["seq"].as_u64().expect("checked lifecycle sequence")
}

/// Exercise ordinary page application in the existing chain-destination regression.
#[cfg(all(test, unix))]
pub(super) fn apply(
    state: &Path,
    snapshot: &mut Snapshot,
    hosts: &Pages,
    rejected: &mut BTreeSet<String>,
    daemon: bool,
) -> (bool, bool) {
    apply_pages(
        state,
        snapshot,
        hosts,
        rejected,
        daemon.then_some(&mut Replay::new()),
    )
}
