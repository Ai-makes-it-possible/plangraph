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
use std::time::Duration;

const PAGE_SIZE: u64 = 100;

#[derive(Deserialize, Serialize)]
struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<PathBuf>,
    record: Value,
}

impl Entry {
    /// A journal entry without a snapshot must name a supported release step and run.
    fn decode(bytes: &[u8]) -> io::Result<Self> {
        let entry: Self = serde_json::from_slice(bytes)?;
        if entry.path.is_none()
            && !(entry.record["run_id"].as_str().is_some_and(valid_run_id)
                && entry.record["chain_step"]
                    .as_str()
                    .is_some_and(super::chain_record::is_release_notice))
        {
            return Err(invalid("invalid lifecycle chain notice"));
        }
        Ok(entry)
    }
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
        let entry = Entry::decode(&fs::read(&path)?)?;
        if entry.path.is_some() {
            rows.push(projection(&entry.record));
        }
    }
    Ok(rows)
}

impl<'a> Journal<'a> {
    fn open(state: &'a Path) -> io::Result<Self> {
        let dir = state.join("run-lifecycle");
        ensure_private_dir(&dir)?;
        #[cfg(unix)]
        fs::File::open(state)?.sync_all()?;
        let lock = lock_with_retry(&dir.join("lock"), Duration::from_secs(3), &mut rand::rng())
            .map_err(io::Error::other)?;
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
            .map(|bytes| Entry::decode(&bytes))
            .transpose()
    }

    fn watermark(&self) -> io::Result<u64> {
        watermark(&self.dir)
    }

    fn complete(&self, seq: u64, entry: &Entry) -> io::Result<()> {
        if let Some(path) = &entry.path {
            self.complete_record(path, &entry.record)?;
        }
        durable_write(&self.dir.join("published"), seq.to_string().as_bytes())
    }

    /// Publish the run projection owed by a run snapshot.
    fn complete_record(&self, relative: &Path, record: &Value) -> io::Result<()> {
        if !valid_relative(relative) {
            return Err(invalid("invalid lifecycle record path"));
        }
        let path = self.state.join(relative);
        durable_write(&path, &serde_json::to_vec_pretty(record)?)?;
        if let Some(id) = record["run_id"].as_str().filter(|id| valid_run_id(id)) {
            if record["external_owner"].is_object() {
                let active = self.dir.join("external").join(id);
                if record["ended"].is_null() {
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
        Ok(())
    }

    /// Reserve a durable notification before completing its publication.
    fn append(&self, published: u64, entry: &Entry) -> io::Result<u64> {
        let seq = published
            .checked_add(1)
            .filter(|seq| *seq < u64::MAX)
            .ok_or_else(|| invalid("lifecycle sequence exhausted"))?;
        durable_write(&self.row_path(seq), &serde_json::to_vec(entry)?)?;
        Ok(seq)
    }

    fn recover(&self) -> io::Result<u64> {
        let published = self.watermark()?;
        if let Some(entry) = self.row(published + 1)? {
            self.complete(published + 1, &entry)?;
            return Ok(published + 1);
        }
        Ok(published)
    }
}

/// Project bounded execution metadata for owner reads and fleet review reports.
fn projection(record: &Value) -> Value {
    let phase = match record["status"].as_str() {
        Some("queued") => "queued",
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

/// Publish a snapshot, failing a native startup write whose cancellation already settled.
pub fn publish(state: &Path, path: &Path, record: &Value) -> io::Result<()> {
    if super::record::native_supervisor_signalled(record) {
        let mut orphaned = record.clone();
        if record["error"].is_null() || record["error"] == record["reason"] {
            orphaned["error"] = json!("orphaned");
        }
        orphaned["reason"] = json!("orphaned");
        return publish_snapshot(state, path, &orphaned, None, false);
    }
    publish_snapshot(state, path, record, None, false)
}

/// Apply a recovered outcome only while the published snapshot still matches its evidence.
pub fn publish_recovered(
    state: &Path,
    path: &Path,
    before: &Value,
    after: &Value,
) -> io::Result<()> {
    publish_snapshot(state, path, after, Some(before), false)
}

/// Wake lifecycle consumers when a chain file changed without changing the run's status.
pub(super) fn chain_changed(state: &Path, run: &str) -> io::Result<()> {
    let path = super::record::run_dir(state, run)
        .map_err(io::Error::other)?
        .join("record.json");
    match super::record_file::read_json(&path) {
        Ok(row) => publish_snapshot(state, &path, &row, Some(&row), true),
        Err(super::record_file::ReadError::Missing) => Ok(()),
        Err(super::record_file::ReadError::Invalid) => Err(invalid("chain run record unreadable")),
    }
}

/// Carry a release step even on a computer that has no run snapshot for its writer.
pub(super) fn publish_chain_notice(
    state: &Path,
    run: &str,
    file: &str,
    save: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let journal = Journal::open(state)?;
    let published = journal.recover()?;
    let entry = Entry {
        path: None,
        record: json!({"run_id": run, "chain_step": file}),
    };
    // A recovered page looks up the current receipt, so an interruption can
    // leave an empty notice but cannot lose notification of a saved receipt.
    let seq = journal.append(published, &entry)?;
    save()?;
    journal.complete(seq, &entry)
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
    chain_changed: bool,
) -> io::Result<()> {
    let relative = path
        .strip_prefix(state)
        .map_err(|_| invalid("record outside state root"))?;
    if !valid_relative(relative) || !record["run_id"].as_str().is_some_and(valid_run_id) {
        return Err(invalid("invalid lifecycle record identity"));
    }
    let journal = Journal::open(state)?;
    let published = journal.recover()?;
    let previous =
        read_optional(path)?.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let record = if chain_changed {
        // A metadata update can win the race without adding its own journal entry.
        previous
            .as_ref()
            .filter(|saved| saved["run_id"] == record["run_id"])
            .ok_or_else(|| invalid("chain run record changed during publication"))?
    } else {
        if expected.is_some() && previous.as_ref() != expected {
            return Ok(());
        }
        record
    };
    if let Some(saved) = &previous {
        if settled_stop_wins(saved, record) {
            return if saved["run_kind"] == "native-codex" {
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "native startup cancelled",
                ))
            } else {
                Ok(())
            };
        }
        if !chain_changed && projection(saved) == projection(record) {
            return atomic_write_private(path, &serde_json::to_vec_pretty(record)?);
        }
    }
    let entry = Entry {
        path: Some(relative.to_owned()),
        record: record.clone(),
    };
    let seq = journal.append(published, &entry)?;
    journal.complete(seq, &entry)
}

#[path = "lifecycle_page.rs"]
mod paging;
pub use paging::page;

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;
