//! Runtime-owned activity and state files.

use super::System;
use crate::host::{Host, JobState, Process};
use crate::record::{Agent, Record};
use std::path::{Path, PathBuf};

/// Whether the roster supplies a unique live job or positive evidence of its absence.
pub(super) enum Worker {
    Live(String),
    Gone,
    Unknown,
}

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
    /// Inspect the roster for the exact handle. Stale entries do not name a current job.
    pub(super) fn roster_worker(&self, path: &Path, handle: &str, after: Option<u64>) -> Worker {
        use std::io::{BufReader, Read};
        let Some(file) = open_runtime_file(path, after) else {
            return Worker::Unknown;
        };
        let mut live = None;
        let Ok(body) = serde_json::from_reader::<_, serde_json::Value>(BufReader::new(
            file.take(8 * 1024 * 1024),
        )) else {
            return Worker::Unknown;
        };
        let Some(workers) = body["workers"].as_object() else {
            return Worker::Unknown;
        };
        for (key, worker) in workers {
            let Some(session) = worker["sessionId"]
                .as_str()
                .filter(|session| !session.is_empty())
            else {
                // An unidentified worker could be the handle whose absence we need to prove.
                return Worker::Unknown;
            };
            if session != handle {
                continue;
            }
            let start = worker["procStart"]
                .as_u64()
                .or_else(|| worker["procStart"].as_str()?.parse().ok())
                .filter(|n| *n > 0);
            let pid = worker["pid"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 1);
            let Some((pid, start)) = pid.zip(start) else {
                return Worker::Unknown;
            };
            match self.process(pid) {
                Process::Live(actual) if actual == start => {
                    if live.is_some()
                        || key.is_empty()
                        || !key.bytes().all(|b| b.is_ascii_alphanumeric())
                    {
                        return Worker::Unknown;
                    }
                    live = Some(key.clone());
                }
                Process::Unknown => return Worker::Unknown,
                Process::Live(_) | Process::Gone => {}
            }
        }
        live.map_or(Worker::Gone, Worker::Live)
    }

    /// A resume child can exit while its detached Claude worker continues to run.
    pub(super) fn recorded_claude_gone(&self, rec: &Record) -> bool {
        let identity = |rec: &Record| {
            if let Some(receipt) = crate::resume::saved_receipt(rec, rec.resume_round()) {
                return Some((receipt.child, receipt.launched_ns));
            }
            if rec.resume_round() > 0 {
                return None;
            }
            let id = crate::launch::Identity {
                pid: u32::try_from(rec.u64("pid")?).ok()?,
                start: rec.u64("pid_start")?,
            };
            id.valid()
                .then_some((id, rec.u64("ts")?.checked_mul(1_000_000_000)?))
        };
        let Some((child, boundary)) = identity(rec) else {
            return false;
        };
        let child_gone = match self.process(child.pid) {
            Process::Gone => true,
            Process::Live(actual) => actual != child.start,
            Process::Unknown => false,
        };
        child_gone
            && claude_roster()
                .zip(rec.handle())
                .is_some_and(|(path, handle)| {
                    matches!(
                        self.roster_worker(&path, handle, Some(boundary)),
                        Worker::Gone
                    )
                })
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
                let transcript = claude_transcript(&config, rec);
                transcript
                    .into_iter()
                    .chain(job_state_path(&config, rec))
                    .filter_map(|path| mtime_ns(&path))
                    .max()
            }
            Agent::Codex => newest(codex_rollouts(&home, rec.handle()?)),
            // OpenCode keeps one shared database: without a per-session `activity_path` the
            // session has no activity signal and is never reaped as idle.
            Agent::OpenCode => None,
        }
    }
}

/// Open a regular runtime file and optionally require a post-launch modification.
pub(super) fn open_runtime_file(path: &Path, after: Option<u64>) -> Option<std::fs::File> {
    let file = crate::record::open_regular(path).ok()?;
    if let Some(after) = after {
        let written = file
            .metadata()
            .ok()?
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        if written.as_nanos() <= u128::from(after) {
            return None;
        }
    }
    Some(file)
}

/// Resolve the configured daemon roster without starting or contacting the daemon.
pub(super) fn claude_roster() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CLAUDE_DAEMON_ROSTER") {
        return Some(path.into());
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(runtime_claude_config(&home).join("daemon/roster.json"))
}

/// Use the wrapper's physical worktree path, retaining transcripts saved under a legacy alias.
pub(super) fn claude_transcript(config: &Path, rec: &Record) -> Option<PathBuf> {
    let cwd = rec.str("cwd")?;
    let handle = rec.handle()?;
    let canonical = Path::new(cwd).canonicalize().ok();
    let canonical = canonical.as_deref().and_then(Path::to_str).unwrap_or(cwd);
    let transcript = transcript_path(config, canonical, handle);
    if cwd != canonical
        && transcript
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Some(transcript_path(config, cwd, handle));
    }
    Some(transcript)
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
