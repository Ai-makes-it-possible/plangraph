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

pub fn publish(state: &Path, path: &Path, record: &Value) -> io::Result<()> {
    publish_snapshot(state, path, record, None)
}

/// Apply a recovered outcome only while the published snapshot still matches its evidence.
pub fn publish_recovered(
    state: &Path,
    path: &Path,
    before: &Value,
    after: &Value,
) -> io::Result<()> {
    publish_snapshot(state, path, after, Some(before))
}

/// Serialize cancellation updates for legacy producers without activating their journal.
pub fn publish_cancellation_projection(path: &Path, record: &Value) -> io::Result<()> {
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
    if previous["run_kind"] == "native-codex" || previous["ended"].is_null() {
        return false;
    }
    let cancelled = previous["status"] == "cancelled";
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

fn publish_snapshot(
    state: &Path,
    path: &Path,
    record: &Value,
    expected: Option<&Value>,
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
    if expected.is_some() && previous.as_ref() != expected {
        return Ok(());
    }
    // The canceller owns the terminal outcome even if the original runner
    // publishes an exit based on its older running snapshot.
    if previous
        .as_ref()
        .is_some_and(|previous| settled_stop_wins(previous, record))
    {
        return Ok(());
    }
    if previous
        .as_ref()
        .is_some_and(|previous| projection(previous) == projection(record))
    {
        return atomic_write_private(path, &serde_json::to_vec_pretty(record)?);
    }
    let entry = Entry {
        path: relative.to_owned(),
        record: record.clone(),
    };
    let seq = published
        .checked_add(1)
        .filter(|seq| *seq < u64::MAX)
        .ok_or_else(|| invalid("lifecycle sequence exhausted"))?;
    durable_write(&journal.row_path(seq), &serde_json::to_vec(&entry)?)?;
    journal.complete(seq, &entry)
}

pub fn page(state: &Path, mut cursor: u64) -> io::Result<Value> {
    if !state.join("run-lifecycle").exists() && cursor == 0 {
        return Ok(json!({"rows": [], "next_cursor": 0, "more": false, "review_projection": 1}));
    }
    let journal = Journal::open(state)?;
    let published = journal.recover()?;
    if cursor > published {
        return Err(invalid("lifecycle cursor is ahead of this host"));
    }
    let end = published.min(cursor.saturating_add(PAGE_SIZE));
    let mut rows = Vec::new();
    while cursor < end {
        cursor += 1;
        let entry = journal
            .row(cursor)?
            .ok_or_else(|| invalid("missing lifecycle entry"))?;
        let mut row = projection(&entry.record);
        row["seq"] = json!(cursor);
        rows.push(row);
    }
    Ok(
        json!({"rows": rows, "next_cursor": cursor, "more": cursor < published,
        "review_projection": 1}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Admission timeout owns the final outcome after a successful stop in either publisher.
    #[test]
    fn admission_timeout_survives_a_late_runner_write() {
        for journal in [false, true] {
            let state = tempfile::tempdir().unwrap();
            let path = state.path().join("runs/run-admission/record.json");
            let publish = |record: &Value| {
                if journal {
                    super::publish(state.path(), &path, record).unwrap();
                } else {
                    publish_cancellation_projection(&path, record).unwrap();
                }
            };
            let stored = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
            let cancelled =
                json!({"run_id":"run-admission", "status":"cancelled", "exit_code":1, "ended":2});
            let mut timeout = cancelled.clone();
            timeout["status"] = json!("failed");
            timeout["reason"] = json!("base_admission_timeout");
            timeout["error"] = json!("base_admission_timeout");
            timeout["ended"] = json!(3);
            publish(&cancelled);
            let mut foreign = timeout.clone();
            foreign["run_id"] = json!("run-foreign");
            publish(&foreign);
            assert_eq!(stored(), cancelled);
            publish(&timeout);
            assert_eq!(stored(), timeout);
            publish(
                &json!({"run_id":"run-admission", "status":"failed", "exit_code":137, "ended":4}),
            );
            assert_eq!(stored(), timeout);
        }
    }
}
