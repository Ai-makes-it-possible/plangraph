//! The real host: processes, /proc, git, the runtimes' own state files.

use crate::host::{line_has, Host, JobState, Process};
use crate::launch::{Claim, ClaimProcess, Identity};
use crate::record::{Agent, Record};
use std::io::Write;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(target_os = "linux")]
mod launch;
#[cfg(target_os = "linux")]
pub(crate) use launch::read_identity;
#[cfg(target_os = "linux")]
pub use launch::start_wrapper;
mod runtime;
pub use runtime::{
    claude_config_dir, codex_rollouts, job_state_path, parse_job_state, transcript_path,
};
use runtime::{
    claude_roster, claude_transcript, mtime_ns, open_runtime_file, runtime_claude_config, Worker,
};

/// How long a signalled process may take to exit before the stop counts as failed.
pub const EXIT_WAIT_MS: i32 = 10_000;

/// Pin a Linux process identity across inspection and signalling.
#[cfg(target_os = "linux")]
fn pidfd_open(pid: u32) -> std::io::Result<OwnedFd> {
    // SAFETY: pidfd_open takes a pid and zero flags and returns a new descriptor we own.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fd is a fresh, valid descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

pub struct System {
    /// Where /proc is (a test points it at a made-up tree).
    pub proc_root: PathBuf,
    /// Milliseconds `terminate` waits for the process to exit (`EXIT_WAIT_MS`).
    pub exit_wait_ms: i32,
    pub log_file: PathBuf,
    /// Set when a log line could not be persisted; the process then exits non-zero.
    pub log_failed: bool,
}

fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

impl Host for System {
    fn now(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    /// Launch a Linux process group owned by the claim wrapper.
    #[cfg(target_os = "linux")]
    fn spawn_claim(&mut self, state: &Path, pr_dir: &Path, claim: &Claim) -> Result<(), String> {
        std::env::current_exe()
            .and_then(|exe| start_wrapper(&exe, state, pr_dir, claim))
            .map(drop)
            .map_err(|error| error.to_string())
    }

    /// Keep a claim unresolved where process identity is unavailable.
    #[cfg(not(target_os = "linux"))]
    fn spawn_claim(&mut self, _state: &Path, _pr_dir: &Path, _claim: &Claim) -> Result<(), String> {
        Err("launch-requires-linux".into())
    }

    /// Check the sidecar's Linux process evidence without searching argv.
    fn claim_process(&self, identity: Identity, claim: &Claim) -> ClaimProcess {
        #[cfg(target_os = "linux")]
        {
            self.inspect_claim(identity, claim)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (identity, claim);
            ClaimProcess::Unknown
        }
    }

    fn run(&mut self, cwd: Option<&Path>, argv: &[String]) -> Result<String, String> {
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).stdin(Stdio::null());
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        let out = cmd.output().map_err(|e| format!("{}: {e}", argv[0]))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        Err(format!(
            "{} exit {}: {}",
            argv[0],
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ))
    }

    /// Read process identity from Linux procfs.
    #[cfg(target_os = "linux")]
    fn process(&self, pid: u32) -> Process {
        match std::fs::read_to_string(self.proc_root.join(format!("{pid}/stat"))) {
            Ok(stat) => classify(&stat, pid),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Process::Gone,
            Err(_) => Process::Unknown,
        }
    }

    /// Signal the recorded Linux process and confirm exit.
    #[cfg(target_os = "linux")]
    fn terminate(&mut self, pid: u32, start: u64) -> Result<(), String> {
        let fd = match pidfd_open(pid) {
            Ok(fd) => fd,
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => return Ok(()),
            Err(e) => return Err(format!("pidfd_open {pid}: {e}")),
        };
        // The descriptor now pins one process: check it is the recorded one, then signal
        // through the descriptor, so a pid reused in between is never hit.
        match self.process(pid) {
            Process::Live(s) if s == start => {}
            Process::Gone => return Ok(()),
            Process::Live(_) => return Err(format!("pid {pid} belongs to another process")),
            Process::Unknown => return Err(format!("pid {pid} state unreadable")),
        }
        let sent = unsafe {
            // SAFETY: signals only the process the descriptor pins; no siginfo, no flags.
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                libc::SIGTERM,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if sent < 0 {
            let e = std::io::Error::last_os_error();
            return if e.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(format!("signal {pid}: {e}"))
            };
        }
        // A pidfd becomes readable when its process exits: wait for that, never assume it.
        let mut p = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd on a descriptor this function owns.
        let ready = unsafe { libc::poll(&mut p, 1, self.exit_wait_ms) };
        if ready > 0 {
            Ok(())
        } else {
            Err(format!(
                "pid {pid} still running {}s after SIGTERM",
                EXIT_WAIT_MS / 1000
            ))
        }
    }

    /// Preserve unknown identity on hosts without Linux procfs.
    #[cfg(not(target_os = "linux"))]
    fn process(&self, _pid: u32) -> Process {
        Process::Unknown
    }

    /// Refuse to stop a process without the Linux identity and exit checks.
    #[cfg(not(target_os = "linux"))]
    fn terminate(&mut self, _pid: u32, _start: u64) -> Result<(), String> {
        Err("process termination requires Linux pidfds".into())
    }

    fn has_children(&self, pid: u32) -> Option<bool> {
        let mut readable = false;
        for entry in std::fs::read_dir(&self.proc_root).ok()?.flatten() {
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            readable = true;
            if parent_pid(&stat) == Some(u64::from(pid)) {
                return Some(true);
            }
        }
        readable.then_some(false)
    }

    /// Identify a worktree by its filesystem identity and Git directory.
    #[cfg(unix)]
    fn worktree_id(&self, cwd: &Path) -> Option<String> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(cwd).ok()?;
        let git_dir = git(cwd, &["rev-parse", "--absolute-git-dir"])?;
        Some(format!("{}:{}:{git_dir}", meta.dev(), meta.ino()))
    }

    /// Preserve unknown identity on hosts without Unix device and inode metadata.
    #[cfg(not(unix))]
    fn worktree_id(&self, _cwd: &Path) -> Option<String> {
        None
    }

    /// Verify that both idle markers belong to this invocation, in turn order.
    fn turn_ended(&self, rec: &Record) -> Option<bool> {
        // Nanoseconds, and strictly after: a marker from the same instant as the activity (or
        // the same second) cannot prove that the turn the activity belongs to has ended.
        let marker = mtime_ns(Path::new(rec.str("turn_end_path")?))?;
        let activity = self.activity_ns(rec)?;
        Some(
            marker > activity
                && rec.resume_boundary_ns().is_none_or(|boundary| {
                    marker > u128::from(boundary) && activity > u128::from(boundary)
                }),
        )
    }

    fn mem_available_mb(&self) -> Option<u64> {
        let text = std::fs::read_to_string(self.proc_root.join("meminfo")).ok()?;
        let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
        Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? / 1024)
    }

    fn git_head(&self, cwd: &Path) -> Option<String> {
        git(cwd, &["rev-parse", "HEAD"])
    }

    /// Include untracked files when deciding whether the same checkout can resume.
    fn worktree_clean(&self, cwd: &Path) -> Option<bool> {
        git(cwd, &["status", "--porcelain", "--untracked-files=normal"]).map(|s| s.is_empty())
    }

    /// Resolve Claude's usual transcript and the unique local Codex rollout for this handle.
    fn transcript_file(&self, rec: &Record) -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let handle = rec.handle()?;
        match rec.agent() {
            Agent::Claude => claude_transcript(&runtime_claude_config(&home), rec),
            Agent::Codex => {
                let mut rollouts = codex_rollouts(&home, handle);
                if rollouts.len() == 1 {
                    rollouts.pop()
                } else {
                    None
                }
            }
            Agent::OpenCode => None,
        }
    }

    /// Read the current Claude job mapping without starting a daemon.
    fn resumed_job_id(&self, rec: &Record) -> Option<String> {
        match self.roster_worker(&claude_roster()?, rec.handle()?, None) {
            Worker::Live(job) => Some(job),
            Worker::Gone | Worker::Unknown => None,
        }
    }

    /// Confirm that neither the recorded child nor a matching daemon worker is live.
    fn claude_worker_gone(&self, rec: &Record) -> bool {
        self.recorded_claude_gone(rec)
    }

    /// Require resumed activity to be newer than the invocation's launch boundary.
    fn activity_ts(&self, rec: &Record) -> Option<u64> {
        let activity = self.activity_ns(rec)?;
        if rec
            .resume_boundary_ns()
            .is_some_and(|boundary| activity <= u128::from(boundary))
        {
            return None;
        }
        u64::try_from(activity / 1_000_000_000).ok()
    }

    /// Read a job state belonging to this invocation.
    fn job_state(&self, rec: &Record) -> Option<JobState> {
        use std::io::Read;
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let path = job_state_path(&runtime_claude_config(&home), rec)?;
        let mut file = open_runtime_file(&path, rec.resume_boundary_ns())?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        parse_job_state(&text)
    }

    fn log_has(&self, event: &str, fields: &[(&str, &str)]) -> bool {
        std::fs::read_to_string(&self.log_file)
            .is_ok_and(|t| t.lines().any(|l| line_has(l, event, fields)))
    }

    fn log(&mut self, line: &str) -> bool {
        let line = format!("ts={} {line}", self.now());
        println!("{line}");
        let appended = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_file)
            .and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = appended {
            eprintln!(
                "pg-session-resume: cannot append to {}: {e}",
                self.log_file.display()
            );
            self.log_failed = true;
            return false;
        }
        true
    }
}

/// Whether the whole process (every thread) has exited, as the kernel reports it through a
/// pidfd; None when that cannot be asked. A zombie leader's state letter says nothing about its
/// other threads, and a scan of /proc can miss one that is being replaced.
#[cfg(target_os = "linux")]
fn exited(pid: u32) -> Option<bool> {
    let fd = match pidfd_open(pid) {
        Ok(fd) => fd,
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => return Some(true),
        Err(_) => return None,
    };
    let mut p = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd on a descriptor this function owns; zero timeout.
    match unsafe { libc::poll(&mut p, 1, 0) } {
        n if n > 0 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

/// What the `/proc/<pid>/stat` text of `pid` says about the process. A zombie leader whose other
/// threads still run is a running process: only the kernel's word on the whole thread group
/// (the pidfd) ends it, never the state letter and never a scan of /proc.
#[cfg(target_os = "linux")]
pub fn classify(stat: &str, pid: u32) -> Process {
    match (proc_state(stat), proc_start_ticks(stat)) {
        (Some('Z' | 'X'), Some(start)) => match exited(pid) {
            Some(true) => Process::Gone,
            Some(false) => Process::Live(start),
            None => Process::Unknown,
        },
        (Some('Z' | 'X'), None) => Process::Unknown,
        (Some(_), Some(start)) => Process::Live(start),
        _ => Process::Unknown,
    }
}

/// Field 3 of /proc/<pid>/stat (the state letter), counted from the last `)`.
pub fn proc_state(stat: &str) -> Option<char> {
    stat[stat.rfind(')')? + 1..]
        .split_whitespace()
        .next()?
        .chars()
        .next()
}

/// Field 4 of /proc/<pid>/stat (the parent pid), counted from the last `)`.
pub fn parent_pid(stat: &str) -> Option<u64> {
    stat[stat.rfind(')')? + 1..]
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// Field 22 of /proc/<pid>/stat (start time in clock ticks); the command name in
/// field 2 may hold spaces and parentheses, so count from the last `)`.
pub fn proc_start_ticks(stat: &str) -> Option<u64> {
    stat[stat.rfind(')')? + 1..]
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}
