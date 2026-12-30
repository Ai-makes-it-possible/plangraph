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

/// Publish forward progress and replay positions together, at most one replay query per poll.
pub(super) fn collect_with_query(
    state: &Path,
    directory: &Path,
    budget: Duration,
    daemon: bool,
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
    let started = Instant::now();
    let mut rejected = BTreeSet::new();
    let mut changed = false;
    let mut first_query = true;
    loop {
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        let snapshot = &mut projection.snapshot;
        let replay = &mut projection.chain_replay;
        let cursors: Cursors = snapshot
            .hosts
            .iter()
            .map(|(host, owner)| (host.clone(), owner.cursor))
            .collect();
        let more = match query(&cursors, remaining) {
            Ok(output) => {
                snapshot.error = None;
                let remaining = budget.saturating_sub(started.elapsed());
                let recovery = if first_query && !remaining.is_zero() {
                    query_replay(&mut query, &cursors, replay, &output, remaining)
                } else {
                    Pages::new()
                };
                let (pending, advanced) = apply_pages(
                    state,
                    snapshot,
                    &output,
                    &mut rejected,
                    daemon.then_some((replay, &recovery)),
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
        first_query = false;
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
    View::from_snapshot(projection.snapshot)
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

/// Ask the same trusted route for one historical page per eligible host.
fn query_replay(
    query: &mut impl FnMut(&Cursors, Duration) -> Result<Pages, String>,
    cursors: &Cursors,
    replay: &Replay,
    forward: &Pages,
    budget: Duration,
) -> Pages {
    let mut request = cursors.clone();
    let mut eligible = BTreeSet::new();
    for (host, window) in replay {
        if forward
            .get(host)
            .is_some_and(|page| page["next_cursor"].is_u64())
            && request.get_mut(host).is_some_and(|cursor| {
                let through = window.through.unwrap_or(*cursor);
                if window.cursor < through && through <= *cursor {
                    *cursor = window.cursor;
                    true
                } else {
                    false
                }
            })
        {
            eligible.insert(host.as_str());
        }
    }
    if eligible.is_empty() {
        return Pages::new();
    }
    match query(&request, budget) {
        Ok(mut pages) => {
            pages.retain(|host, _| eligible.contains(host.as_str()));
            pages
        }
        Err(error) => {
            eprintln!("owner projection alarm: chain replay query: {error}");
            Pages::new()
        }
    }
}

/// Track each host's imports and freshness independently of other hosts.
fn apply_pages(
    state: &Path,
    snapshot: &mut Snapshot,
    hosts: &Pages,
    rejected: &mut BTreeSet<String>,
    mut recovery: Option<(&mut Replay, &Pages)>,
) -> (bool, bool) {
    let now = chrono::Utc::now().timestamp();
    let mut more = false;
    let mut changed = false;
    snapshot.hosts.retain(|host, _| hosts.contains_key(host));
    if let Some((replay, _)) = &mut recovery {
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
            if recovery.is_some() {
                eprintln!(
                    "owner projection alarm: {host} did not return a contiguous lifecycle page"
                );
            }
            continue;
        };
        if let Some((replay, pages)) = &mut recovery {
            match apply_chain(
                state,
                host,
                owner,
                rows,
                replay.get(host).copied(),
                pages.get(host),
            ) {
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
    historical: Option<&Value>,
) -> Result<Option<Window>, String> {
    if let Some((window, page)) = replay.as_mut().zip(historical) {
        let check = Owner {
            cursor: window.cursor,
            ..Owner::default()
        };
        if let Some((history, next, _)) = check.checked_page(page) {
            let through = window.through.unwrap_or(owner.cursor);
            for row in history.iter().take_while(|row| sequence(row) <= through) {
                if import_row(state, host, row, (owner, rows), true)? {
                    window.remember(sequence(row));
                }
            }
            if next < through {
                window.cursor = next;
                window.through = Some(through);
            } else if let Some(seq) = window.missed {
                *window = Window::new(seq);
            } else {
                replay = None;
            }
        }
    }
    for row in rows {
        if import_row(state, host, row, (owner, rows), false)? {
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
        daemon.then_some((&mut Replay::new(), &Pages::new())),
    )
}
