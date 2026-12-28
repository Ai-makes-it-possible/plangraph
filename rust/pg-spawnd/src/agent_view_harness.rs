//! Incremental Codex and Claude telemetry, local to the inventory collector.
use pg_worker_core::{
    resource_history::{
        harness::{project, session_tag, Session, Tokens, MAX_RECORDS},
        DAY,
    },
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, UNIX_EPOCH},
};

#[path = "agent_view_harness_checkout.rs"]
pub(super) mod checkout;
#[path = "agent_view_harness_events.rs"]
mod events;
#[cfg(test)]
#[path = "agent_view_harness_tests.rs"]
mod tests;
#[path = "agent_view_harness_walk.rs"]
mod walk;

const RETAIN: i64 = 7 * DAY;
const MAX_LINE: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Harness {
    Codex,
    Claude,
}

#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    offset: u64,
    modified: i64,
    identity: Option<(u64, u64)>,
    cwd: Option<PathBuf>,
    summary: Session,
    claude_usage: BTreeMap<String, Tokens>,
    #[serde(default = "already_seen")]
    identified: bool,
    #[serde(default)]
    skipping: bool,
}

/// Older cursors already had their checkout observed.
fn already_seen() -> bool {
    true
}

impl Cursor {
    /// Keep the first checkout facts and try to fill its repository while time remains.
    fn identify(&mut self, repositories: &mut BTreeMap<PathBuf, Option<String>>, until: Instant) {
        if let Some(cwd) = &self.cwd {
            if !self.identified {
                checkout::identify(cwd, &mut self.summary);
                self.identified = true;
            }
            if self.summary.repository.is_none() && Instant::now() < until {
                self.summary.repository = checkout::resolve(cwd, repositories, until);
            }
        }
    }

    /// Open a regular file without following a link or waiting on a named pipe.
    fn scan(
        &mut self,
        path: &Path,
        harness: Harness,
        deadline: Instant,
        repositories: &mut BTreeMap<PathBuf, Option<String>>,
    ) -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let mut file = options.open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino()))
        };
        #[cfg(not(unix))]
        let identity = None;
        if meta.len() < self.offset || self.identity != identity {
            *self = Self::default();
        }
        self.identity = identity;
        self.modified = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |at| at.as_secs() as i64);
        self.identify(repositories, deadline);
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        while Instant::now() < deadline {
            if self.skipping {
                let pending = reader.fill_buf()?;
                if pending.is_empty() {
                    break;
                }
                let end = pending.iter().position(|byte| *byte == b'\n');
                let count = end.map_or(pending.len(), |at| at + 1);
                reader.consume(count);
                self.offset += count as u64;
                self.skipping = end.is_none();
                continue;
            }
            line.clear();
            let count = reader
                .by_ref()
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut line)?;
            let ended = line.last() == Some(&b'\n');
            if count as u64 > MAX_LINE {
                self.summary.skipped_lines = self.summary.skipped_lines.saturating_add(1);
                self.skipping = !ended;
                self.offset += count as u64;
            } else if ended {
                self.offset += count as u64;
                if let Ok(row) = serde_json::from_slice::<Value>(&line) {
                    self.event(&row, harness);
                    if !self.identified && self.cwd.is_some() {
                        self.identify(repositories, deadline);
                    }
                }
            } else {
                break;
            }
        }
        if !self.claude_usage.is_empty() {
            self.summary.tokens = Some(self.claude_usage.values().fold(
                Tokens::default(),
                |a, b| Tokens {
                    input: a.input.saturating_add(b.input),
                    cached_input: a.cached_input.saturating_add(b.cached_input),
                    cache_creation: a.cache_creation.saturating_add(b.cache_creation),
                    output: a.output.saturating_add(b.output),
                    reasoning: a.reasoning.saturating_add(b.reasoning),
                    total: a.total.saturating_add(b.total),
                },
            ));
        }
        Ok(())
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Checkpoint {
    cursors: BTreeMap<PathBuf, Cursor>,
    walks: [walk::Walk; 2],
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Saved {
    Current(Checkpoint),
    OffsetsOnly(BTreeMap<PathBuf, Cursor>),
}

struct Snapshot {
    rows: Vec<Session>,
    incomplete: bool,
    skipped: u64,
}

impl Snapshot {
    /// Attach roles from the existing inventory read, then bound and sanitize the wire rows.
    fn publish(self, roles: &checkout::Roles) -> Value {
        let mut sessions: BTreeMap<String, Session> = BTreeMap::new();
        for mut row in self.rows {
            roles.apply(&mut row);
            if row.branch.is_none() && row.role.is_none() {
                continue;
            }
            let Some(row) = project(&json!(row)) else {
                continue;
            };
            let current = sessions
                .entry(row.id.clone())
                .or_insert_with(|| row.clone());
            if row.last > current.last {
                *current = row;
            }
        }
        let mut rows: Vec<_> = sessions.into_values().collect();
        rows.sort_unstable_by(|a, b| b.last.cmp(&a.last).then(a.id.cmp(&b.id)));
        let complete = !self.incomplete && self.skipped == 0 && rows.len() <= MAX_RECORDS;
        rows.truncate(MAX_RECORDS);
        json!({"records":rows,"complete":complete,"skipped_lines":self.skipped})
    }
}

/// Scan both harnesses with room left to save local offsets and return a usable snapshot.
fn collect(
    home: &Path,
    now: i64,
    until: Instant,
    publish: impl FnOnce(Snapshot),
) -> io::Result<()> {
    let cache = home.join(".local/state/plangraph");
    ensure_private_dir(&cache)?;
    let path = cache.join("agents-harness-cursors.json");
    let _lock = pg_worker_core::lockfile::lock_private(
        &path.with_extension("lock"),
        Duration::from_millis(30),
    )
    .map_err(io::Error::other)?;
    let mut state = match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes)? {
            Saved::Current(state) => state,
            Saved::OffsetsOnly(cursors) => Checkpoint {
                cursors,
                ..Checkpoint::default()
            },
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Checkpoint::default(),
        Err(error) => return Err(error),
    };
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    let claude =
        std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from);
    let start = Instant::now();
    let halfway = start + until.saturating_duration_since(start) / 2;
    let mut incomplete = false;
    let cutoff = now - RETAIN;
    let mut repositories = BTreeMap::new();
    for (walk, (root, depth, harness, end)) in state.walks.iter_mut().zip([
        (codex.join("sessions"), 3, Harness::Codex, halfway),
        (claude.join("projects"), 1, Harness::Claude, until),
    ]) {
        walk.begin(&root, depth);
        while walk.pending() && Instant::now() < end {
            let Ok(Some(file)) = walk.step(matches!(harness, Harness::Codex)) else {
                continue;
            };
            if !recent(&file, cutoff) {
                continue;
            }
            let cursor = state.cursors.entry(file.clone()).or_default();
            incomplete |= cursor.scan(&file, harness, end, &mut repositories).is_err()
                || Instant::now() >= end;
        }
        incomplete |= walk.incomplete();
    }
    state.cursors.retain(|_, cursor| cursor.modified >= cutoff);
    publish(Snapshot {
        skipped: state.cursors.values().fold(0_u64, |total, cursor| {
            total.saturating_add(cursor.summary.skipped_lines)
        }),
        rows: state
            .cursors
            .values()
            .map(|cursor| cursor.summary.clone())
            .collect(),
        incomplete,
    });
    atomic_write_private(&path, &serde_json::to_vec(&state)?)
}

/// Ignore transcripts outside the retention window before reopening them.
fn recent(path: &Path, cutoff: i64) -> bool {
    fs::symlink_metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|stamp| stamp.duration_since(UNIX_EPOCH).ok())
        .is_some_and(|stamp| stamp.as_secs() as i64 >= cutoff)
}

/// Budget the transcript scan separately from checkpointing and receiving its partial answer.
pub(super) fn start(home: &Path, now: i64) -> impl FnOnce(checkout::Roles) -> Value {
    let limit = super::agent_view_measure::budget() / 3;
    let start = Instant::now();
    let end = start + limit;
    let scan_end = start + limit / 2;
    let (sender, receiver) = mpsc::channel();
    let (finished, saved) = mpsc::channel();
    let home = home.to_owned();
    std::thread::spawn(move || {
        let result = collect(&home, now, scan_end, |snapshot| {
            let _ = sender.send(snapshot);
        });
        let _ = finished.send(result);
    });
    move |roles| {
        let left = || end.saturating_duration_since(Instant::now());
        if let Ok(mut snapshot) = receiver.recv_timeout(left()) {
            snapshot.incomplete |= !matches!(saved.recv_timeout(left()), Ok(Ok(())));
            snapshot.publish(&roles)
        } else {
            let reason = match saved.recv_timeout(left()) {
                Ok(Err(error)) => super::agent_view::why(&error),
                _ => "timeout",
            };
            json!({"reason":reason,"complete":false})
        }
    }
}
