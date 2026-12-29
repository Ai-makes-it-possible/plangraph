use super::record_io;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error("bad run id")]
    BadRunId,
    #[error("unknown run id")]
    Unknown,
    #[error("invalid run record")]
    Invalid,
    #[error("event must be an object with a string event")]
    BadEvent,
    #[error("terminal status cannot change")]
    Terminal,
    #[error("invalid status transition")]
    BadTransition,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
    Stalled,
    StalledNoLeg,
    Timeout,
    Refused,
    Limited,
    DryRun,
    NeedsInput,
    Orphaned,
    ReviewUnseated,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Stalled => "stalled",
            Self::StalledNoLeg => "stalled_no_leg",
            Self::Timeout => "timeout",
            Self::Refused => "refused",
            Self::Limited => "limited",
            Self::DryRun => "dry_run",
            Self::NeedsInput => "needs_input",
            Self::Orphaned => "orphaned",
            Self::ReviewUnseated => REVIEW_UNSEATED,
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Queued,
            Self::Running,
            Self::Completed,
            Self::Failed,
            Self::Cancelled,
            Self::Stalled,
            Self::StalledNoLeg,
            Self::Timeout,
            Self::Refused,
            Self::Limited,
            Self::DryRun,
            Self::NeedsInput,
            Self::Orphaned,
            Self::ReviewUnseated,
        ]
        .into_iter()
        .find(|s| s.as_str() == value)
    }
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

/// A writer ended with a head that still needs a review seat.
pub const REVIEW_UNSEATED: &str = "review_unseated";
/// Exit status used when a native writer or batch parks before review.
pub const REVIEW_UNSEATED_EXIT: i32 = 12;

/// Whether the persisted status is terminal, including legacy runner spellings.
pub fn is_terminal_status(status: &str) -> bool {
    match Status::parse(status) {
        Some(status) => status.is_terminal(),
        None => matches!(
            status,
            "timed_out" | "killed" | "succeeded" | "skipped" | "terminated_after_answer"
        ),
    }
}

/// Whether an active run holds a writer place on its computer: every role but review and
/// research, controllers and hand starts included.
pub fn holds_writer_place(role: &str, status: &str) -> bool {
    !releases_ownership(status) && role != "review" && role != "research"
}

/// Whether a local record occupies a writer place under the spawner's admission cap.
pub fn counts_against_writer_cap(row: &Value) -> bool {
    let text = |key: &str| row[key].as_str().unwrap_or_default();
    holds_writer_place(text("role"), text("status"))
        && !matches!(text("status"), "queued" | "unknown" | "stopped")
        && row["ended"].is_null()
        && row["writer_place_released"] != true
        && row["origin_receipt"] != true
        && row["overflow_remote"] != true
}

/// The dispatch adapter uses a negative exit code for a native supervisor terminated by a signal.
pub fn native_supervisor_signalled(record: &Value) -> bool {
    record["run_kind"] == "native-codex"
        && record["status"] == "failed"
        && record["exit_code"].as_i64().is_some_and(|code| code < 0)
}

/// Whether a persisted run status releases its item and worktree ownership.
pub fn releases_ownership(status: &str) -> bool {
    !matches!(status, "limited" | "needs_input" | "orphaned") && is_terminal_status(status)
}

#[cfg(test)]
#[test]
fn unseated_review_is_terminal_and_releases_ownership() {
    let status = Status::parse(REVIEW_UNSEATED).expect("persisted native status");
    assert_eq!(status.as_str(), REVIEW_UNSEATED);
    assert!(is_terminal_status(REVIEW_UNSEATED));
    assert!(releases_ownership(REVIEW_UNSEATED));
}

/// The most item keys one card or run record holds (a batch or a landed part).
pub const MAX_ITEM_KEYS: usize = 50;
/// Inherited only by agent commands whose run record can prove helper ownership.
pub const HELPER_OWNER_ENV: &str = "PLANGRAPH_MCP_OWNER_RECORD";

/// Whether `value` is an item key as run records and cards accept it: a project of
/// alphanumerics and `._-`, a colon, and an id of at most 180 characters of alphanumerics and
/// `._:-` (the id may hold further colons); at most 200 characters in all.
pub fn valid_item_key(value: &str) -> bool {
    let Some((project, id)) = value.split_once(':') else {
        return false;
    };
    value.len() <= 200
        && !project.is_empty()
        && !id.is_empty()
        && id.len() <= 180
        && project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// Collapse repeated project prefixes while retaining colons within the item ID.
pub fn normalize_item_key(key: &str) -> String {
    let Some((project, mut id)) = key.split_once(':') else {
        return key.to_owned();
    };
    let prefix = format!("{project}:");
    while id.len() > prefix.len() && id.starts_with(&prefix) {
        id = &id[prefix.len()..];
    }
    format!("{project}:{id}")
}

pub fn valid_run_id(id: &str) -> bool {
    id.strip_prefix("run-").is_some_and(|s| {
        (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}
pub fn run_dir(state: &Path, id: &str) -> Result<PathBuf, RecordError> {
    if !valid_run_id(id) {
        return Err(RecordError::BadRunId);
    }
    Ok(state.join("runs").join(id))
}
pub fn new_run_id() -> String {
    format!("run-{:032x}", rand::random::<u128>())
}
pub fn new_job_id() -> String {
    format!("job-{:08x}", rand::random::<u32>())
}

pub struct RunRecord {
    fields: Map<String, Value>,
    path: PathBuf,
}
impl RunRecord {
    pub fn create(
        state: &Path,
        run_id: &str,
        host: &str,
        base: Map<String, Value>,
        initial: Status,
        now: f64,
    ) -> Result<Self, RecordError> {
        let path = run_dir(state, run_id)?.join("record.json");
        let mut fields = json!({
            "started": now, "ended": null, "exit_code": null, "host": host,
            "wait_cmd": format!("plangraph-spawn wait {run_id}"),
            "attempts": [], "events": [], "stdout_tail": "", "stderr_tail": "",
            "served_model": "unwitnessed", "served_family": "unwitnessed",
            "served_witness_reason": "no authenticated harness telemetry; skipped or unobserved leg"
        })
        .as_object()
        .unwrap()
        .clone();
        fields.extend(base);
        fields.insert("run_id".into(), json!(run_id));
        fields.insert("status".into(), json!(initial.as_str()));
        if initial.is_terminal() {
            fields.insert("ended".into(), json!(now));
        }
        let record = Self { fields, path };
        record.save()?;
        Ok(record)
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }
    pub fn set(&mut self, key: &str, value: Value) {
        self.fields.insert(key.into(), value);
    }
    pub fn status(&self) -> Option<Status> {
        Status::parse(self.get("status")?.as_str()?)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn to_value(&self) -> Value {
        Value::Object(self.fields.clone())
    }
    pub fn push_event(&mut self, value: Value) -> Result<(), RecordError> {
        if !value.is_object() || value.get("event").and_then(Value::as_str).is_none() {
            return Err(RecordError::BadEvent);
        }
        self.fields
            .entry("events")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or(RecordError::BadEvent)?
            .push(value);
        Ok(())
    }
    pub fn transition(&mut self, to: Status, now: f64) -> Result<(), RecordError> {
        use Status::*;
        let from = self.status().ok_or(RecordError::BadTransition)?;
        if from.is_terminal() {
            return Err(RecordError::Terminal);
        }
        if !matches!(
            (from, to),
            (Queued, Running | Cancelled | Failed | Refused | NeedsInput)
                | (
                    Running,
                    Completed
                        | Failed
                        | Cancelled
                        | Stalled
                        | StalledNoLeg
                        | Timeout
                        | NeedsInput
                        | Orphaned
                        | ReviewUnseated
                )
        ) {
            return Err(RecordError::BadTransition);
        }
        self.set("status", json!(to.as_str()));
        if to.is_terminal() {
            self.set("ended", json!(now));
            let delta = self
                .path
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .and_then(|state| {
                    crate::fleet_series::run_delta(
                        &state.join("fleet"),
                        self.get("host")?.as_str()?,
                        self.get("started")?.as_f64()?,
                        now,
                    )
                });
            self.set("oom_kill_delta", json!(delta));
        }
        if to == Orphaned {
            self.set("exit_code", Value::Null);
        }
        if to == Failed
            && self
                .get("exit_code")
                .is_none_or(|v| v.is_null() || v.as_f64() == Some(0.0))
        {
            self.set("exit_code", json!(1));
        }
        Ok(())
    }
    pub fn save(&self) -> Result<(), RecordError> {
        let root = self
            .path
            .parent()
            .and_then(Path::parent)
            .filter(|runs| runs.file_name().is_some_and(|name| name == "runs"))
            .and_then(Path::parent);
        if let Some(root) = root {
            return Ok(super::lifecycle::publish(
                root,
                &self.path,
                &json!(self.fields),
            )?);
        }
        let bytes = serde_json::to_vec_pretty(&self.fields).map_err(|_| RecordError::Invalid)?;
        Ok(record_io::atomic_write_private(&self.path, &bytes)?)
    }
    pub fn read(state: &Path, run_id: &str) -> Result<Self, RecordError> {
        Self::read_path(run_dir(state, run_id)?.join("record.json"))
    }
    pub fn read_path(path: impl AsRef<Path>) -> Result<Self, RecordError> {
        let path = path.as_ref();
        let text = record_io::read_retry(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                RecordError::Unknown
            } else {
                RecordError::Io(e)
            }
        })?;
        Self::parse(path, &text)
    }

    /// Read a regular local record with a strict byte limit in an automatic process pass.
    #[cfg(target_os = "linux")]
    pub(crate) fn read_bounded(path: &Path, limit: usize) -> Result<Self, RecordError> {
        Self::parse(path, &record_io::read_bounded_regular(path, limit)?)
    }

    /// Decode the same record format for both the regular and bounded readers.
    fn parse(path: &Path, text: &str) -> Result<Self, RecordError> {
        let Value::Object(fields) = serde_json::from_str(text).map_err(|_| RecordError::Invalid)?
        else {
            return Err(RecordError::Invalid);
        };
        Ok(Self {
            fields,
            path: path.into(),
        })
    }
}
