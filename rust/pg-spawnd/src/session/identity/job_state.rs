use super::{in_checkout, prelaunch};
use crate::record_file::{open_record, read_json, MAX_RECORD_BYTES};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Locate the state of a validated short job ID.
pub(super) fn path(config: &Path, id: &str) -> PathBuf {
    config
        .join("jobs")
        .join(id.to_ascii_lowercase())
        .join("state.json")
}

/// A job's state as observed after launch admission.
pub(super) struct JobState {
    record: Value,
    new_directory: bool,
}

impl JobState {
    /// Read the state and the age of its directory. A rewrite of stale state cannot prove birth.
    pub(super) fn read(path: &Path, admission: u128) -> Option<Self> {
        let file = open_record(path).ok()?;
        let info = file.metadata().ok()?;
        if !since(info.modified().ok()?, admission) || info.len() > MAX_RECORD_BYTES {
            return None;
        }
        let record = serde_json::from_reader(file.take(MAX_RECORD_BYTES)).ok()?;
        let new_directory = path
            .parent()
            .and_then(|dir| dir.symlink_metadata().ok())
            .filter(|info| info.is_dir())
            .and_then(|info| info.created().ok())
            .is_some_and(|time| since(time, admission));
        Some(Self {
            record,
            new_directory,
        })
    }

    /// Match the job's reported identifiers to a live candidate from the agents roster.
    pub(super) fn proves_start(&self, job: &str, id: &str, cwd: &Path) -> bool {
        self.new_directory
            && matches!(
                self.record["state"].as_str(),
                Some("working" | "running" | "blocked")
            )
            && self.agrees_with_job(job)
            && self.record["sessionId"]
                .as_str()
                .is_some_and(|sid| sid.eq_ignore_ascii_case(id))
            && self.record["cwd"]
                .as_str()
                .map(Path::new)
                .is_some_and(|path| path.is_absolute() && in_checkout(path, cwd))
    }

    /// A fresh acknowledged job can report a failure before it has a live worker.
    pub(super) fn failure(
        &self,
        job: &str,
        id: Option<&str>,
        baseline: &BTreeSet<String>,
        cwd: &Path,
    ) -> Option<String> {
        if self.record["sessionId"].as_str().is_some_and(|session| {
            !crate::session::request::valid_id(session)
                || prelaunch(baseline, session)
                || id.is_some_and(|expected| !session.eq_ignore_ascii_case(expected))
        }) || !self.agrees_with_job(job)
            || self.record["cwd"]
                .as_str()
                .is_some_and(|path| !in_checkout(Path::new(path), cwd))
        {
            return None;
        }
        failure_detail(&self.record)
    }

    /// A state file already keyed by job ID may omit the field, but it cannot contradict it.
    fn agrees_with_job(&self, job: &str) -> bool {
        self.record["jobId"]
            .as_str()
            .is_none_or(|id| id.eq_ignore_ascii_case(job))
    }
}

/// Compare filesystem times to the timestamp of the admission receipt.
fn since(time: SystemTime, cutoff: u128) -> bool {
    time.duration_since(UNIX_EPOCH)
        .is_ok_and(|age| age.as_millis() >= cutoff)
}

/// Read a failed ordinary launch's diagnostic from its job record.
pub(super) fn startup_failure(path: &Path) -> Option<String> {
    failure_detail(&read_json(path).ok()?)
}

/// Use the first nonempty line of a terminal startup diagnostic.
fn failure_detail(record: &Value) -> Option<String> {
    (record["state"] == "failed").then(|| {
        record["detail"]
            .as_str()
            .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
            .map_or_else(
                || "Claude job failed".into(),
                |line| line.trim().chars().take(240).collect(),
            )
    })
}
