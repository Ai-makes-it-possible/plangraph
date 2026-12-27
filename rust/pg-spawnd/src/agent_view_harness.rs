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
}

/// The UTC timestamp of a harness event.
fn stamp(row: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(row.as_str()?)
        .ok()
        .map(|at| at.timestamp())
}

/// A session id is only accepted from the harness's UUID field.
fn id(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    if value.len() != 36
        || !value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    Some(session_tag(value))
}

/// Claude reports independent per-message counts. Codex reports cumulative counters.
fn tokens(value: &Value, harness: Harness) -> Option<Tokens> {
    let input = value["input_tokens"].as_u64()?;
    let output = value["output_tokens"].as_u64()?;
    let cached_input = match harness {
        Harness::Codex => value["cached_input_tokens"].as_u64(),
        Harness::Claude => value["cache_read_input_tokens"].as_u64(),
    }
    .unwrap_or_default();
    let cache_creation = value["cache_creation_input_tokens"]
        .as_u64()
        .unwrap_or_default();
    let reasoning = value["reasoning_output_tokens"]
        .as_u64()
        .unwrap_or_default();
    let total = match harness {
        Harness::Codex => value["total_tokens"].as_u64()?,
        Harness::Claude => input
            .saturating_add(cached_input)
            .saturating_add(cache_creation)
            .saturating_add(output),
    };
    Some(Tokens {
        input,
        cached_input,
        cache_creation,
        output,
        reasoning,
        total,
    })
}

impl Cursor {
    /// Fold only named metadata, discarding the rest of the decoded line.
    fn event(&mut self, row: &Value, harness: Harness) {
        let Some(at) = stamp(&row["timestamp"]) else {
            return;
        };
        match harness {
            Harness::Codex => self.codex(row, at),
            Harness::Claude => self.claude(row, at),
        }
    }

    /// Codex provides the turn boundaries and a cumulative usage object.
    fn codex(&mut self, row: &Value, at: i64) {
        let body = &row["payload"];
        match (row["type"].as_str(), body["type"].as_str()) {
            (Some("session_meta"), _) => {
                let Some(id) = id(&body["id"]) else { return };
                self.summary.id = id;
                self.summary.started = Some(stamp(&body["timestamp"]).unwrap_or(at));
                self.cwd = body["cwd"].as_str().map(PathBuf::from);
            }
            (Some("turn_context"), _) => {
                self.summary.model = body["model"]
                    .as_str()
                    .map(str::to_owned)
                    .or(self.summary.model.take());
                self.summary.ended = None;
            }
            (Some("event_msg"), Some("task_started")) => self.summary.ended = None,
            (Some("event_msg"), Some("task_complete" | "turn_aborted")) => {
                self.summary.ended = Some(at)
            }
            (Some("event_msg"), Some("token_count")) => {
                if let Some(usage) = tokens(&body["info"]["total_token_usage"], Harness::Codex) {
                    self.summary.tokens = Some(usage);
                }
            }
            _ => return,
        }
        self.summary.last = Some(self.summary.last.unwrap_or(at).max(at));
    }

    /// Claude assistant entries can repeat the same message with updated usage.
    fn claude(&mut self, row: &Value, at: i64) {
        if row["isSidechain"] == true || !matches!(row["type"].as_str(), Some("user" | "assistant"))
        {
            return;
        }
        let Some(id) = id(&row["sessionId"]) else {
            return;
        };
        self.summary.id = id;
        self.summary.started = Some(self.summary.started.unwrap_or(at).min(at));
        self.summary.last = Some(self.summary.last.unwrap_or(at).max(at));
        if let Some(path) = row["cwd"].as_str() {
            self.cwd = Some(path.into());
        }
        let msg = &row["message"];
        if row["type"] != "assistant" {
            return;
        }
        if let Some(model) = msg["model"]
            .as_str()
            .filter(|model| !model.starts_with('<'))
        {
            self.summary.model = Some(model.into());
        }
        if let Some((key, usage)) = msg["id"]
            .as_str()
            .zip(tokens(&msg["usage"], Harness::Claude))
        {
            self.claude_usage.insert(key.to_owned(), usage);
        }
    }

    /// Open a regular file without following a link or waiting on a named pipe.
    fn scan(&mut self, path: &Path, harness: Harness, deadline: Instant) -> io::Result<()> {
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
            line.clear();
            let count = reader
                .by_ref()
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut line)?;
            if count as u64 > MAX_LINE && line.last() != Some(&b'\n') {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if count == 0 || line.last() != Some(&b'\n') {
                break;
            }
            self.offset += count as u64;
            if let Ok(row) = serde_json::from_slice::<Value>(&line) {
                self.event(&row, harness);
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

/// Atomically save local offsets and emit only the validated summaries from those offsets.
fn collect(home: &Path, state: &Path, now: i64, until: Instant) -> io::Result<Value> {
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
    discover(
        &codex.join("sessions"),
        3,
        Harness::Codex,
        until,
        &mut paths,
    )?;
    discover(
        &claude.join("projects"),
        1,
        Harness::Claude,
        until,
        &mut paths,
    )?;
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
    let mut incomplete = false;
    for (_, file, harness) in paths {
        if Instant::now() >= until {
            incomplete = true;
            break;
        }
        let cursor = cursors.entry(file.clone()).or_default();
        incomplete |= cursor.scan(&file, harness, until).is_err();
        if let Some(cwd) = &cursor.cwd {
            checkout::identify(cwd, &mut cursor.summary);
        }
    }
    cursors.retain(|_, cursor| cursor.modified >= cutoff);
    checkout::roles(state, &mut cursors, until);
    incomplete |= Instant::now() >= until;
    atomic_write_private(&path, &serde_json::to_vec(&cursors)?)?;
    let mut sessions: BTreeMap<String, Session> = BTreeMap::new();
    for cursor in cursors.values() {
        if cursor.summary.branch.is_none() && cursor.summary.role.is_none() {
            continue;
        }
        if let Some(row) = project(&json!(cursor.summary)) {
            let current = sessions
                .entry(row.id.clone())
                .or_insert_with(|| row.clone());
            if row.last > current.last {
                *current = row;
            }
        }
    }
    let mut rows: Vec<_> = sessions.into_values().collect();
    rows.sort_unstable_by(|a, b| b.last.cmp(&a.last).then(a.id.cmp(&b.id)));
    incomplete |= rows.len() > MAX_RECORDS;
    rows.truncate(MAX_RECORDS);
    Ok(json!({"records":rows,"complete":!incomplete}))
}

/// Keep slow or inaccessible local storage within the inventory budget.
pub(super) fn start(home: &Path, state: &Path, now: i64) -> impl FnOnce() -> Value {
    let limit = super::agent_view_measure::budget() / 3;
    let end = Instant::now() + limit;
    let (sender, receiver) = mpsc::channel();
    let (home, state) = (home.to_owned(), state.to_owned());
    std::thread::spawn(move || {
        let _ = sender.send(collect(&home, &state, now, end));
    });
    move || match receiver.recv_timeout(end.saturating_duration_since(Instant::now())) {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => json!({"reason":super::agent_view::why(&error)}),
        Err(_) => json!({"reason":"timeout"}),
    }
}
