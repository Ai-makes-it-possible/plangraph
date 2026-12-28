//! A private host journal. Each immutable row carries the record publication
//! obligation, and the watermark advances only after the projection is durable.
use super::record::valid_run_id;
use super::record_io::{atomic_write_private, ensure_private_dir};
use crate::lockfile::{lock_with_retry, LockGuard};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

const PAGE_SIZE: u64 = 100;
const LOCK_WAIT: Duration = Duration::from_secs(3);
pub const NATIVE_HANDOFF_RECEIPT: &str = "batch-handoff.json";

#[derive(Deserialize, Serialize)]
struct Entry {
    path: PathBuf,
    record: Value,
}

struct Journal<'a> {
    state: &'a Path,
    dir: PathBuf,
    _lock: LockGuard,
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn durable_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_private(path, bytes)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn valid_relative(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "record.json")
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn watermark(dir: &Path) -> io::Result<u64> {
    read_optional(&dir.join("published"))?
        .map(|bytes| {
            std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|seq| *seq < u64::MAX)
                .ok_or_else(|| invalid("invalid lifecycle publication watermark"))
        })
        .transpose()
        .map(|seq| seq.unwrap_or(0))
}

/// The outcomes published after `cutoff`, newest first. Nothing is recovered or written.
pub fn published_since(state: &Path, cutoff: i64) -> io::Result<Vec<Value>> {
    let dir = state.join("run-lifecycle");
    let mut rows = Vec::new();
    for seq in (1..=watermark(&dir)?).rev() {
        let path = dir.join(format!("{seq}.json"));
        let written = fs::metadata(&path)?.modified()?;
        let written = written
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        if i64::try_from(written.as_secs()).is_ok_and(|at| at < cutoff) {
            break;
        }
        let entry: Entry = serde_json::from_slice(&fs::read(&path)?).map_err(io::Error::other)?;
        rows.push(projection(&entry.record));
    }
    Ok(rows)
}

impl<'a> Journal<'a> {
    fn open(state: &'a Path) -> io::Result<Self> {
        Self::open_for(state, LOCK_WAIT)
    }

    /// Open with the caller's lock budget, including a single immediate attempt.
    fn open_for(state: &'a Path, wait: Duration) -> io::Result<Self> {
        let dir = state.join("run-lifecycle");
        ensure_private_dir(&dir)?;
        #[cfg(unix)]
        fs::File::open(state)?.sync_all()?;
        let lock =
            lock_with_retry(&dir.join("lock"), wait, &mut rand::rng()).map_err(
                |error| match error {
                    crate::lockfile::LockError::Timeout if wait.is_zero() => {
                        io::ErrorKind::WouldBlock.into()
                    }
                    error => io::Error::other(error),
                },
            )?;
        Ok(Self {
            state,
            dir,
            _lock: lock,
        })
    }

    fn row_path(&self, seq: u64) -> PathBuf {
        self.dir.join(format!("{seq}.json"))
    }

    fn row(&self, seq: u64) -> io::Result<Option<Entry>> {
        read_optional(&self.row_path(seq))?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(io::Error::other))
            .transpose()
    }

    fn watermark(&self) -> io::Result<u64> {
        watermark(&self.dir)
    }

    fn complete(&self, seq: u64, entry: &Entry) -> io::Result<()> {
        if !valid_relative(&entry.path) {
            return Err(invalid("invalid lifecycle record path"));
        }
        let path = self.state.join(&entry.path);
        durable_write(&path, &serde_json::to_vec_pretty(&entry.record)?)?;
        if let Some(id) = entry.record["run_id"]
            .as_str()
            .filter(|id| valid_run_id(id))
        {
            if entry.record["external_owner"].is_object() {
                let active = self.dir.join("external").join(id);
                if entry.record["ended"].is_null() {
                    durable_write(&active, b"")?;
                } else {
                    match fs::remove_file(&active) {
                        Ok(()) => {
                            #[cfg(unix)]
                            fs::File::open(active.parent().unwrap())?.sync_all()?;
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }
        #[cfg(unix)]
        for parent in path.ancestors().skip(2).take_while(|p| *p != self.state) {
            fs::File::open(parent)?.sync_all()?;
        }
        #[cfg(unix)]
        fs::File::open(self.state)?.sync_all()?;
        durable_write(&self.dir.join("published"), seq.to_string().as_bytes())
    }

    fn recover(&self) -> io::Result<u64> {
        let published = self.watermark()?;
        if let Some(entry) = self.row(published + 1)? {
            self.complete(published + 1, &entry)?;
            return Ok(published + 1);
        }
        Ok(published)
    }

    fn append(&self, published: u64, path: &Path, record: &Value) -> io::Result<()> {
        if !valid_relative(path) || !record["run_id"].as_str().is_some_and(valid_run_id) {
            return Err(invalid("invalid lifecycle record identity"));
        }
        let entry = Entry {
            path: path.to_owned(),
            record: record.clone(),
        };
        let seq = published
            .checked_add(1)
            .filter(|seq| *seq < u64::MAX)
            .ok_or_else(|| invalid("lifecycle sequence exhausted"))?;
        durable_write(&self.row_path(seq), &serde_json::to_vec(&entry)?)?;
        self.complete(seq, &entry)
    }
}

/// Recognize a native supervisor in an owner record or its lifecycle projection.
pub fn native_supervisor_started(record: &Value) -> bool {
    record["supervisor_started"] == true || record["batch_steps_file"].is_string()
}

/// Read the launcher's durable confirmation that it released this supervisor.
pub fn native_handoff_released(path: &Path) -> bool {
    super::record_file::read_json(&path.with_file_name(NATIVE_HANDOFF_RECEIPT))
        .is_ok_and(|receipt| receipt == true)
}

/// Save the release receipt independently, then publish it on the current run snapshot.
pub fn publish_native_handoff_release(state: &Path, path: &Path, owned: &Value) -> io::Result<()> {
    let relative = path
        .strip_prefix(state)
        .map_err(|_| invalid("record outside state root"))?;
    if !valid_relative(relative) {
        return Err(invalid("invalid lifecycle record path"));
    }
    let receipt = durable_write(&path.with_file_name(NATIVE_HANDOFF_RECEIPT), b"true");
    let journal = Journal::open(state)?;
    let published = journal.recover()?;
    let mut current =
        super::record_file::read_json(path).map_err(|_| invalid("invalid lifecycle record"))?;
    if [
        "run_id",
        "supervisor_pid",
        "supervisor_pid_start",
        "registration_starter_pid",
        "registration_starter_start",
    ]
    .iter()
    .any(|key| current[*key] != owned[*key])
    {
        return Err(invalid("writer ownership changed after handoff"));
    }
    if !native_supervisor_started(&current) {
        current["supervisor_started"] = json!(true);
        journal.append(published, relative, &current)?;
    }
    receipt
}

/// Project bounded execution metadata, distinguishing native registration from a started supervisor.
fn projection(record: &Value) -> Value {
    let native_writer = record["run_kind"] == "native-codex" && record["role"] == "implement";
    let supervisor_started = native_writer && native_supervisor_started(record);
    let phase = match record["status"].as_str() {
        Some("queued") => "queued",
        Some("running")
            if native_writer
                && record["registration_starter_pid"].is_u64()
                && !supervisor_started =>
        {
            "queued"
        }
        Some("running") => "started",
        _ => "ended",
    };
    let mut event = json!({"phase":phase});
    for key in [
        "run_id",
        "host",
        "role",
        "item_key",
        "status",
        "run_kind",
        "started",
        "ended",
        "exit_code",
        "child_run_id",
        "generation",
        "resume_number",
        "final_head",
        "head_sha",
        "reason",
        "review_of",
    ] {
        if let Some(value) = record
            .get(key)
            .filter(|v| v.is_null() || v.is_number() || v.as_str().is_some_and(|s| s.len() <= 2048))
        {
            event[key] = value.clone();
        }
    }
    if record["ended"].is_number()
        && matches!(record["status"].as_str(), Some("failed" | "refused"))
    {
        if let Some(error) = record["error"].as_str().filter(|error| error.len() <= 2048) {
            event["error"] = json!(crate::redact::redact(error));
        }
    }
    if supervisor_started {
        event["supervisor_started"] = json!(true);
    }
    if event["role"] == "review" || event["role"] == "judge" {
        let attempts: Vec<Value> = record["attempts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|attempt| {
                json!({
                    "status": attempt["status"].as_str(),
                    "exit_code": attempt["exit_code"].as_i64(),
                })
            })
            .collect();
        event["attempts"] = json!(attempts);
    }
    if let Value::Object(review) = super::review_signal::fields(record) {
        event
            .as_object_mut()
            .expect("lifecycle projection object")
            .extend(review);
    }
    event
}

pub fn recover(state: &Path) -> io::Result<()> {
    if state.join("run-lifecycle").exists() {
        Journal::open(state)?.recover()?;
    }
    Ok(())
}

/// Inspect the projected record under the journal lock without waiting or recovering.
pub fn try_inspect(
    state: &Path,
    path: &Path,
    inspect: impl FnOnce(&Value) -> io::Result<()>,
) -> io::Result<Value> {
    let _journal = Journal::open_for(state, Duration::ZERO)?;
    let current =
        super::record_file::read_json(path).map_err(|_| invalid("invalid lifecycle record"))?;
    inspect(&current)?;
    Ok(current)
}

/// Inspect the recovered record and optionally publish an update without waiting for the lock.
pub fn try_update(
    state: &Path,
    path: &Path,
    update: impl FnOnce(&Value) -> io::Result<Option<Value>>,
) -> io::Result<Value> {
    let relative = path
        .strip_prefix(state)
        .ok()
        .filter(|path| valid_relative(path))
        .ok_or_else(|| invalid("invalid lifecycle record path"))?;
    let journal = Journal::open_for(state, Duration::ZERO)?;
    let published = journal.recover()?;
    let current =
        super::record_file::read_json(path).map_err(|_| invalid("invalid lifecycle record"))?;
    let Some(next) = update(&current)? else {
        return Ok(current);
    };
    if next["run_id"] != current["run_id"] || settled_stop_wins(&current, &next) {
        return Err(invalid("lifecycle update changed a settled record"));
    }
    journal.append(published, relative, &next)?;
    Ok(next)
}

/// Publish a snapshot, failing a native startup write whose cancellation already settled.
pub fn publish(state: &Path, path: &Path, record: &Value) -> io::Result<()> {
    if super::record::native_supervisor_signalled(record) {
        let mut orphaned = record.clone();
        if record["error"].is_null() || record["error"] == record["reason"] {
            orphaned["error"] = json!("orphaned");
        }
        orphaned["reason"] = json!("orphaned");
        return publish_snapshot(state, path, &orphaned, None, None, || Ok(()));
    }
    publish_snapshot(state, path, record, None, None, || Ok(()))
}

/// Apply a recovered outcome only while the published snapshot still matches its evidence.
pub fn publish_recovered(
    state: &Path,
    path: &Path,
    before: &Value,
    after: &Value,
) -> io::Result<()> {
    publish_snapshot(state, path, after, Some(before), None, || Ok(()))
}

/// Apply a recovered snapshot only before the monotonic cutoff, checked under the journal lock.
pub fn publish_recovered_before(
    state: &Path,
    path: &Path,
    before: &Value,
    after: &Value,
    cutoff: Instant,
) -> io::Result<()> {
    publish_recovered_checked(state, path, before, after, Some(cutoff), || {
        if Instant::now() >= cutoff {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    })
}

/// Apply a recovered snapshot after checking its deadline under the journal lock.
pub fn publish_recovered_checked(
    state: &Path,
    path: &Path,
    before: &Value,
    after: &Value,
    cutoff: Option<Instant>,
    check: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    publish_snapshot(state, path, after, Some(before), cutoff, check)
}

/// Wake lifecycle consumers when a chain file changed without changing the run's status.
pub(super) fn chain_changed(state: &Path, run: &str) -> io::Result<()> {
    let path = super::record::run_dir(state, run)
        .map_err(io::Error::other)?
        .join("record.json");
    let journal = Journal::open(state)?;
    let published = journal.recover()?;
    match super::record_file::read_json(&path) {
        Ok(row) => {
            let relative = path
                .strip_prefix(state)
                .map_err(|_| invalid("record outside state root"))?;
            journal.append(published, relative, &row)
        }
        Err(super::record_file::ReadError::Missing) => Ok(()),
        Err(super::record_file::ReadError::Invalid) => Err(invalid("chain run record unreadable")),
    }
}

/// Use the journal for native records and serialize legacy cancellation projections in place.
pub fn publish_cancellation_projection(path: &Path, record: &Value) -> io::Result<()> {
    if record["run_kind"] == "native-codex" {
        let state = path
            .ancestors()
            .nth(3)
            .ok_or_else(|| invalid("native record has no state root"))?;
        return publish(state, path, record);
    }
    let parent = path
        .parent()
        .ok_or_else(|| invalid("record has no run directory"))?;
    ensure_private_dir(parent)?;
    let _guard = lock_with_retry(
        &parent.join("cancel-projection.lock"),
        Duration::from_secs(3),
        &mut rand::rng(),
    )
    .map_err(io::Error::other)?;
    let previous =
        read_optional(path)?.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if previous
        .as_ref()
        .is_some_and(|previous| settled_stop_wins(previous, record))
    {
        return Ok(());
    }
    let marker = parent.join("cancelled");
    if record["status"] == "cancelled" && !marker.is_file() {
        durable_write(&marker, b"")?;
    }
    durable_write(path, &serde_json::to_vec_pretty(record)?)
}

/// Match the legacy admission supervisor's final failure after it stops a child.
fn is_admission_timeout(record: &Value) -> bool {
    record["status"] == "failed"
        && record["reason"] == "base_admission_timeout"
        && record["error"] == "base_admission_timeout"
        && record["exit_code"] == 1
        && record["ended"].is_number()
}

/// Preserve settled outcomes while allowing admission to record the cause of its own stop.
fn settled_stop_wins(previous: &Value, record: &Value) -> bool {
    if previous["ended"].is_null() {
        return false;
    }
    let cancelled = previous["status"] == "cancelled";
    if previous["run_kind"] == "native-codex" {
        // A saved session or bound batch can be reopened by its owning supervisor.
        return cancelled
            && previous["session_id"].is_null()
            && previous["batch_steps_file"].is_null()
            && record["status"] != "cancelled";
    }
    let admission_timed_out = is_admission_timeout(previous);
    if cancelled
        && previous["exit_code"] == 1
        && previous["reason"] != "cancelled_while_queued"
        && previous["run_id"].as_str().is_some_and(valid_run_id)
        && previous["run_id"] == record["run_id"]
        && previous["started"] == record["started"]
        && previous["run_kind"] == record["run_kind"]
        && is_admission_timeout(record)
        && previous["ended"]
            .as_f64()
            .zip(record["ended"].as_f64())
            .is_some_and(|(stopped, ended)| stopped <= ended)
    {
        return false;
    }
    (cancelled || admission_timed_out)
        && (record["run_id"] != previous["run_id"]
            || record["status"] != previous["status"]
            || record["exit_code"] != previous["exit_code"]
            || record["ended"] != previous["ended"]
            || (admission_timed_out && !is_admission_timeout(record)))
}

/// Recover the journal and decide whether to publish while holding its lock.
fn publish_snapshot(
    state: &Path,
    path: &Path,
    record: &Value,
    expected: Option<&Value>,
    cutoff: Option<Instant>,
    check: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let relative = path
        .strip_prefix(state)
        .map_err(|_| invalid("record outside state root"))?;
    if !valid_relative(relative) || !record["run_id"].as_str().is_some_and(valid_run_id) {
        return Err(invalid("invalid lifecycle record identity"));
    }
    let wait = cutoff.map_or(LOCK_WAIT, |end| {
        LOCK_WAIT.min(end.saturating_duration_since(Instant::now()))
    });
    let journal = Journal::open_for(state, wait)?;
    let published = journal.recover()?;
    let previous =
        read_optional(path)?.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if expected.is_some() && previous.as_ref() != expected {
        return Ok(());
    }
    check()?;
    if let Some(saved) = previous {
        if settled_stop_wins(&saved, record) {
            return if saved["run_kind"] == "native-codex" {
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "native startup cancelled",
                ))
            } else {
                Ok(())
            };
        }
        // A new supervisor must be recoverable before it can take responsibility for the run.
        if projection(&saved) == projection(record)
            && saved["supervisor_pid"] == record["supervisor_pid"]
            && saved["supervisor_pid_start"] == record["supervisor_pid_start"]
        {
            return atomic_write_private(path, &serde_json::to_vec_pretty(record)?);
        }
    }
    journal.append(published, relative, record)
}

#[path = "lifecycle_page.rs"]
mod paging;
pub use paging::page;

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;
