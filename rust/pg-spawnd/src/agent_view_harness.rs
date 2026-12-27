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
                    if let Some(cwd) = self.cwd.as_ref().filter(|_| !self.identified) {
                        checkout::identify(cwd, &mut self.summary, repositories, deadline);
                        self.identified = true;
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

/// Walk only the harness's known storage depth and stop enumerating at the deadline.
fn discover(
    root: &Path,
    levels: usize,
    harness: Harness,
    until: Instant,
    paths: &mut Vec<(PathBuf, Harness)>,
) -> io::Result<()> {
    let children = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for child in children {
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let child = child?;
        let kind = child.file_type()?;
        let path = child.path();
        if levels > 0 && kind.is_dir() {
            discover(&path, levels - 1, harness, until, paths)?;
        } else if levels == 0
            && kind.is_file()
            && path.extension().is_some_and(|ext| ext == "jsonl")
            && (!matches!(harness, Harness::Codex)
                || child.file_name().to_string_lossy().starts_with("rollout-"))
        {
            paths.push((path, harness));
        }
    }
    Ok(())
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
    let mut cursors: BTreeMap<PathBuf, Cursor> = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error),
    };
    let mut paths = Vec::new();
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    let claude =
        std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from);
    let remaining = until.saturating_duration_since(Instant::now());
    let mut incomplete = false;
    for (root, levels, harness) in [
        (codex.join("sessions"), 3, Harness::Codex),
        (claude.join("projects"), 1, Harness::Claude),
    ] {
        let discovery_end = Instant::now() + remaining / 8;
        incomplete |= discover(&root, levels, harness, discovery_end, &mut paths).is_err();
    }
    let cutoff = now - RETAIN;
    let mut paths: Vec<_> = paths
        .into_iter()
        .filter_map(|(path, harness)| {
            let meta = fs::symlink_metadata(&path).ok()?;
            let modified = meta
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_secs() as i64;
            (modified >= cutoff).then_some((modified, path, harness))
        })
        .collect();
    paths.sort_unstable_by_key(|row| std::cmp::Reverse(row.0));
    let mut repositories = BTreeMap::new();
    for (_, file, harness) in paths {
        if Instant::now() >= until {
            incomplete = true;
            break;
        }
        let cursor = cursors.entry(file.clone()).or_default();
        incomplete |= cursor
            .scan(&file, harness, until, &mut repositories)
            .is_err();
    }
    cursors.retain(|_, cursor| cursor.modified >= cutoff);
    incomplete |= Instant::now() >= until;
    publish(Snapshot {
        skipped: cursors.values().fold(0_u64, |total, cursor| {
            total.saturating_add(cursor.summary.skipped_lines)
        }),
        rows: cursors
            .values()
            .map(|cursor| cursor.summary.clone())
            .collect(),
        incomplete,
    });
    atomic_write_private(&path, &serde_json::to_vec(&cursors)?)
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
