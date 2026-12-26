//! Spawn the claim owner and inspect only the process identities it records.

use super::{proc_start_ticks, System};
use crate::host::{Host, Process};
use crate::launch::{Claim, ClaimProcess, Identity};
use std::fs;
use std::io;
use std::os::unix::{fs::OpenOptionsExt, process::CommandExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Start the wrapper in its own process group with null stdio and an exact claim binding.
pub fn start_wrapper(exe: &Path, state: &Path, pr_dir: &Path, claim: &Claim) -> io::Result<Child> {
    let state = fs::canonicalize(state)?;
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(state.join("session-lifecycle.log"))?;
    Command::new(exe)
        .args(["launch", "--claim", &claim.id, "--state"])
        .arg(state)
        .arg("--pr-dir")
        .arg(fs::canonicalize(pr_dir)?)
        .current_dir(&claim.cwd)
        .env("PG_RESUME_CLAIM", &claim.id)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
}

/// Read identity even from a child that exited before its parent could wait.
pub(crate) fn read_identity(root: &Path, pid: u32) -> Option<Identity> {
    let stat = fs::read_to_string(root.join(format!("{pid}/stat"))).ok()?;
    let start = proc_start_ticks(&stat)?;
    (pid > 1 && start > 0).then_some(Identity { pid, start })
}

impl System {
    /// Check the pinned PID/start, claim environment and cwd, then recheck the PID/start.
    pub(super) fn inspect_claim(&self, identity: Identity, claim: &Claim) -> ClaimProcess {
        let verify_identity = || match self.process(identity.pid) {
            Process::Live(start) if start == identity.start => ClaimProcess::Matches,
            Process::Live(_) => ClaimProcess::Reused,
            Process::Gone => ClaimProcess::Gone,
            Process::Unknown => ClaimProcess::Unknown,
        };
        let initial = verify_identity();
        if initial != ClaimProcess::Matches {
            return initial;
        }
        let dir = self.proc_root.join(identity.pid.to_string());
        let env = fs::read(dir.join("environ"));
        let cwd = fs::read_link(dir.join("cwd"));
        let last = verify_identity();
        if last != ClaimProcess::Matches {
            return last;
        }
        match (env, cwd) {
            (Ok(env), Ok(cwd)) => {
                let marker = format!("PG_RESUME_CLAIM={}", claim.id);
                if cwd == claim.cwd && env.split(|byte| *byte == 0).any(|v| v == marker.as_bytes())
                {
                    ClaimProcess::Matches
                } else {
                    ClaimProcess::Mismatch
                }
            }
            _ => ClaimProcess::Unknown,
        }
    }
}
