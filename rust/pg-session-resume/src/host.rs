//! Everything the engine needs from the machine, behind one trait so tests run
//! the whole stop loop against a fake.

use crate::launch::{Claim, ClaimProcess, Identity};
use crate::record::Record;
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// What a Claude Code background job reports in `~/.claude/jobs/<job id>/state.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobState {
    /// `done`, `working`, `blocked`, `stopped`, ...
    pub state: String,
    /// Tasks, monitors and queued work still in flight inside the job; None when the
    /// state file does not say (only Some(0) is an idle job).
    pub tasks: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Process {
    /// Alive, with this start time (field 22 of /proc/<pid>/stat).
    Live(u64),
    /// No such process, or it exited and only awaits its parent.
    Gone,
    /// The state could not be read or understood.
    Unknown,
}

pub trait Host {
    fn now(&self) -> u64;
    /// Run to completion; Ok(stdout) or Err(reason).
    fn run(&mut self, cwd: Option<&Path>, argv: &[String]) -> Result<String, String>;
    /// What /proc says about the pid: the start time of a live process (its identity together
    /// with the pid), confirmed gone, or unreadable (not proof of anything).
    fn process(&self, pid: u32) -> Process;
    /// Start the detached owner of a claim that has already been saved by the tick.
    fn spawn_claim(&mut self, state: &Path, pr_dir: &Path, claim: &Claim) -> Result<(), String>;
    /// Check that a live identity is bound to the same claim environment and worktree.
    fn claim_process(&self, identity: Identity, claim: &Claim) -> ClaimProcess;
    /// SIGTERM to exactly the process with this pid and start time, and wait for it to exit.
    /// Ok only when that process is confirmed gone; a pid that now belongs to another process
    /// is never signalled.
    fn terminate(&mut self, pid: u32, start: u64) -> Result<(), String>;
    /// Whether the process has live child processes (a running tool or shell);
    /// None when that cannot be read.
    fn has_children(&self, pid: u32) -> Option<bool>;
    /// Identity of the worktree directory itself (inode and git dir), so a replacement
    /// checkout at the same commit is told apart. None when it cannot be read.
    fn worktree_id(&self, cwd: &Path) -> Option<String>;
    /// A positive end-of-turn signal: Some(true) when the runtime wrote its turn-end marker
    /// strictly after its last activity, Some(false) while a turn may be open, None without a marker.
    fn turn_ended(&self, rec: &Record) -> Option<bool>;
    fn mem_available_mb(&self) -> Option<u64>;
    fn git_head(&self, cwd: &Path) -> Option<String>;
    /// Whether the original Git checkout has no staged, unstaged or untracked changes.
    fn worktree_clean(&self, cwd: &Path) -> Option<bool>;
    /// The current transcript for this exact harness handle, when it can be resolved.
    fn transcript_file(&self, rec: &Record) -> Option<PathBuf>;
    /// Resolve the current background job id for a resumed Claude handle when the roster names it.
    fn resumed_job_id(&self, rec: &Record) -> Option<String>;
    /// Positive evidence that neither the launch child nor a Claude daemon worker remains.
    fn claude_worker_gone(&self, _rec: &Record) -> bool {
        false
    }
    /// Last sign of life of the session (unix seconds), None when the runtime offers none.
    fn activity_ts(&self, rec: &Record) -> Option<u64>;
    /// The runtime's own state of a Claude job, None when unreadable.
    fn job_state(&self, rec: &Record) -> Option<JobState>;
    /// Whether the log holds a line of `event` with exactly these `key=value` fields (a stop
    /// line already written): whole fields, never a prefix of one.
    fn log_has(&self, event: &str, fields: &[(&str, &str)]) -> bool;
    /// Append one line to the log; false when it could not be persisted.
    fn log(&mut self, line: &str) -> bool;
}

/// Whether `line` is an `event=<event>` line carrying every `(key, value)` as the whole field
/// `key=value`: a stop time of 1000 is not a stop time of 100.
pub fn line_has(line: &str, event: &str, fields: &[(&str, &str)]) -> bool {
    let has = |want: String| line.split_whitespace().any(|token| token == want);
    has(format!("event={event}")) && fields.iter().all(|(k, v)| has(format!("{k}={v}")))
}

/// Log a launch diagnostic once per transition and set of fields, without updating the record.
pub(crate) fn log_launch_once(
    host: &mut dyn Host,
    rec: &Record,
    event: &str,
    fields: &[(&str, &str)],
    detail: &str,
) -> bool {
    let name = rec.label();
    let launch = rec.u64("ts").unwrap_or(0).to_string();
    let sequence = rec.sequence().to_string();
    let keys = [
        ("name", name.as_str()),
        ("launch_ts", launch.as_str()),
        ("run", rec.str("run_id").unwrap_or("unknown")),
        ("sequence", sequence.as_str()),
    ];
    let identity: Vec<_> = keys.into_iter().chain(fields.iter().copied()).collect();
    if host.log_has(event, &identity) {
        return true;
    }
    let mut line = format!("event={event}");
    for (key, value) in identity {
        write!(line, " {key}={value}").expect("writing to a String is infallible");
    }
    line.push_str(detail);
    host.log(&line)
}
