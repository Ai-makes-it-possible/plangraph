//! Runtime-owned activity and state files.

use super::System;
use crate::host::{Host, JobState, Process};
use crate::record::{Agent, Record};
use std::path::{Path, PathBuf};

/// Resolve Claude Code's state directory from the configured override or the default.
pub fn claude_config_dir(home: &Path, configured: Option<&Path>) -> PathBuf {
    configured
        .filter(|path| !path.as_os_str().is_empty())
        .map_or_else(|| home.join(".claude"), Path::to_path_buf)
}

/// Resolve a Claude transcript under the runtime configuration directory.
pub fn transcript_path(config: &Path, cwd: &str, session_id: &str) -> PathBuf {
    let dir: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    config
        .join("projects")
        .join(dir)
        .join(format!("{session_id}.jsonl"))
}

impl System {
    /// The job keyed by an exact session handle in the current verified worker roster.
    pub(super) fn roster_job(&self, path: &Path, handle: &str) -> Option<String> {
        let body: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let workers = body.get("workers")?.as_object()?;
        let mut matches = workers.iter().filter(|(key, worker)| {
            if worker["sessionId"] != handle || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return false;
            }
            let start = worker["procStart"]
                .as_u64()
                .or_else(|| worker["procStart"].as_str()?.parse().ok());
            let pid = worker["pid"].as_u64().and_then(|n| u32::try_from(n).ok());
            pid.zip(start)
                .is_some_and(|(pid, start)| self.process(pid) == Process::Live(start))
        });
        let (job, _) = matches.next()?;
        matches.next().is_none().then(|| job.clone())
    }

    /// Last sign of life in nanoseconds since the epoch.
    pub(super) fn activity_ns(&self, rec: &Record) -> Option<u128> {
        let newest = |paths: Vec<PathBuf>| paths.iter().filter_map(|p| mtime_ns(p)).max();
        if let Some(own) = rec.str("activity_path") {
            return newest(vec![PathBuf::from(own)]); // the launcher names the file the runtime writes
        }
        let home = PathBuf::from(std::env::var_os("HOME")?);
        match rec.agent() {
            Agent::Claude => {
                let config = runtime_claude_config(&home);
                let transcript = transcript_path(&config, rec.str("cwd")?, rec.str("session_id")?);
                newest(vec![transcript, job_state_path(&config, rec)?])
            }
            Agent::Codex => newest(codex_rollouts(&home, rec.handle()?)),
            // OpenCode keeps one shared database: without a per-session `activity_path` the
            // session has no activity signal and is never reaped as idle.
            Agent::OpenCode => None,
        }
    }
}

pub(super) fn mtime_ns(path: &Path) -> Option<u128> {
    let m = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos())
}

/// Resolve Claude's state directory for the running supervisor.
pub(super) fn runtime_claude_config(home: &Path) -> PathBuf {
    let configured = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    claude_config_dir(home, configured.as_deref())
}

/// Resolve a Claude launch's canonical job state file under its configuration directory.
pub fn job_state_path(config: &Path, rec: &Record) -> Option<PathBuf> {
    Some(config.join("jobs").join(rec.job_id()?).join("state.json"))
}

/// `rollout-*-<thread>.jsonl` under ~/.codex/sessions/<year>/<month>/<day>/.
/// Resolve the local Codex rollout files for a session handle.
pub fn codex_rollouts(home: &Path, thread: &str) -> Vec<PathBuf> {
    let list = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    let days = list(&home.join(".codex/sessions"))
        .iter()
        .flat_map(|y| list(y))
        .flat_map(|m| list(&m))
        .collect::<Vec<_>>();
    days.iter()
        .flat_map(|d| list(d))
        .filter(|f| {
            f.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("rollout-") && n.ends_with(&format!("-{thread}.jsonl"))
            })
        })
        .collect()
}

/// The job state. `tasks` counts the running tasks and the queued work together and is None
/// when the file does not carry valid counts: a malformed count is never read as zero.
pub fn parse_job_state(text: &str) -> Option<JobState> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let state = v.get("state")?.as_str()?.to_owned();
    let count = |flight: &serde_json::Value, key: &str| match flight.get(key) {
        None => Some(0), // queued work is not reported by every runtime version
        Some(n) => n.as_u64(),
    };
    let tasks = match v.get("inFlight") {
        Some(f) if f.is_object() => f
            .get("tasks")
            .and_then(serde_json::Value::as_u64)
            .zip(count(f, "queued"))
            .zip(count(f, "drainableMonitors"))
            .map(|((t, q), m)| t.saturating_add(q).saturating_add(m)),
        _ => None,
    };
    Some(JobState { state, tasks })
}
