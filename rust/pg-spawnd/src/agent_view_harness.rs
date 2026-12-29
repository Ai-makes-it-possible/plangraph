//! Incremental Codex and Claude telemetry, local to the inventory collector.
use pg_worker_core::{
    resource_history::harness::{
        sanitize, session_tag, Coverage, Page, Session, Tokens, MAX_RECORDS, RETAIN,
    },
    run::{
        record_file::open_record,
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::json;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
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
        let mut file = open_record(path)?;
        let meta = file.metadata()?;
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
                match serde_json::from_slice::<Value>(&line) {
                    Ok(row) if row.is_object() => {
                        self.event(&row, harness);
                        if !self.identified && self.cwd.is_some() {
                            self.identify(repositories, deadline);
                        }
                    }
                    _ => {
                        self.summary.skipped_lines = self.summary.skipped_lines.saturating_add(1);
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
    #[serde(default)]
    offers: BTreeMap<String, u64>,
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
    errors: u64,
}

impl Snapshot {
    /// Offer the least recently offered rows first, with older sessions ahead of newer arrivals.
    fn page(self, roles: &checkout::Roles, now: i64, offers: &mut BTreeMap<String, u64>) -> Page {
        let mut sessions: BTreeMap<String, Session> = BTreeMap::new();
        for mut row in self.rows {
            roles.apply(&mut row);
            if row.branch.is_none() && row.role.is_none() {
                continue;
            }
            let Some(row) = sanitize(row) else {
                continue;
            };
            let current = sessions
                .entry(row.id.clone())
                .or_insert_with(|| row.clone());
            let evidence = |row: &Session| {
                (
                    row.last,
                    row.repository.is_some(),
                    row.tokens.map(|tokens| tokens.total),
                )
            };
            if evidence(&row) > evidence(current) {
                *current = row;
            }
        }
        offers.retain(|id, _| sessions.contains_key(id));
        let mut records: Vec<_> = sessions.into_values().collect();
        records.sort_unstable_by(|a, b| {
            let key = |row: &Session| {
                (
                    row.closed_at(now).is_none(),
                    offers.get(&row.id).copied(),
                    row.last,
                )
            };
            key(a).cmp(&key(b)).then(a.id.cmp(&b.id))
        });
        let backlog = records.len().saturating_sub(MAX_RECORDS);
        records.truncate(MAX_RECORDS);
        let sequence = offers
            .values()
            .copied()
            .max()
            .unwrap_or_default()
            .saturating_add(1);
        for row in &records {
            offers.insert(row.id.clone(), sequence);
        }
        Page {
            records,
            coverage: Coverage {
                complete: !self.incomplete && self.skipped == 0 && self.errors == 0 && backlog == 0,
                skipped_lines: self.skipped,
                scan_errors: self.errors,
                backlog,
                reason: self.incomplete.then(|| "scan_incomplete".into()),
            },
        }
    }
}

/// Scan both harnesses with room left to save local offsets and return a usable snapshot.
fn collect(
    home: &Path,
    now: i64,
    until: Instant,
    roles: impl FnOnce() -> Option<checkout::Roles>,
) -> io::Result<Page> {
    let cache = home.join(".local/state/plangraph");
    ensure_private_dir(&cache)?;
    let path = cache.join("agents-harness-cursors.json");
    let _lock = pg_worker_core::lockfile::lock_private(
        &path.with_extension("lock"),
        Duration::from_millis(30),
    )
    .map_err(io::Error::other)?;
    let mut state = match open_record(&path) {
        Ok(file) => match serde_json::from_reader(BufReader::new(file))? {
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
    let mut errors = 0_u64;
    let cutoff = now - RETAIN;
    let mut repositories = BTreeMap::new();
    for (walk, (root, depth, harness, end)) in state.walks.iter_mut().zip([
        (codex.join("sessions"), 3, Harness::Codex, halfway),
        (claude.join("projects"), 1, Harness::Claude, until),
    ]) {
        let cutoff = walk.begin(&root, depth, cutoff);
        while walk.pending() && Instant::now() < end {
            let file = match walk.step(matches!(harness, Harness::Codex)) {
                Ok(Some(file)) => file,
                Ok(None) => continue,
                Err(_) => {
                    errors = errors.saturating_add(1);
                    continue;
                }
            };
            match recent(&file, cutoff) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    errors = errors.saturating_add(1);
                    continue;
                }
            }
            let cursor = state.cursors.entry(file.clone()).or_default();
            if cursor.scan(&file, harness, end, &mut repositories).is_err() {
                errors = errors.saturating_add(1);
            } else if Instant::now() >= end {
                walk.retry(file);
                break;
            }
        }
        incomplete |= walk.incomplete();
    }
    let roles = roles();
    let missing_roles = roles.is_none();
    let roles = roles.unwrap_or_default();
    state.cursors.retain(|_, cursor| {
        cursor.modified >= cutoff
            || (!state.offers.contains_key(&cursor.summary.id)
                && !cursor.summary.id.is_empty()
                && (cursor.summary.role.is_some() || roles.has(&cursor.summary.id)))
    });
    let mut page = Snapshot {
        skipped: state.cursors.values().fold(0_u64, |total, cursor| {
            total.saturating_add(cursor.summary.skipped_lines)
        }),
        rows: state
            .cursors
            .values()
            .map(|cursor| cursor.summary.clone())
            .collect(),
        incomplete,
        errors,
    }
    .page(&roles, now, &mut state.offers);
    if missing_roles {
        page.coverage.complete = false;
        page.coverage.reason = Some("roles_unavailable".into());
    }
    if atomic_write_private(&path, &serde_json::to_vec(&state)?).is_err() {
        page.coverage.complete = false;
        page.coverage.reason = Some("checkpoint_unavailable".into());
    }
    Ok(page)
}

/// Ignore transcripts outside the retention window before reopening them.
fn recent(path: &Path, cutoff: i64) -> io::Result<bool> {
    let stamp = fs::symlink_metadata(path)?.modified()?;
    Ok(stamp
        .duration_since(UNIX_EPOCH)
        .is_ok_and(|stamp| stamp.as_secs() as i64 >= cutoff))
}

/// Budget the transcript scan separately from checkpointing and receiving its partial answer.
pub(super) fn start(home: &Path, now: i64) -> impl FnOnce(checkout::Roles) -> Page {
    let limit = super::agent_view_measure::budget() / 3;
    let start = Instant::now();
    let end = start + limit;
    let scan_end = start + limit / 2;
    let (sender, receiver) = mpsc::channel();
    let (roles, assigned) = mpsc::channel();
    let home = home.to_owned();
    std::thread::spawn(move || {
        let result = collect(&home, now, scan_end, || {
            assigned
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .ok()
        });
        let _ = sender.send(result);
    });
    move |assigned| {
        let _ = roles.send(assigned);
        let reason = match receiver.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Ok(page)) => return page,
            Ok(Err(error)) => super::agent_view::why(&error),
            Err(_) => "timeout",
        };
        Page {
            coverage: Coverage {
                reason: Some(reason.into()),
                ..Coverage::default()
            },
            ..Page::default()
        }
    }
}
