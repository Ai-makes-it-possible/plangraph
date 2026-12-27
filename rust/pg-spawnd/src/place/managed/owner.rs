//! Dispatch process identities on the origin.
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::path::Path;

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
pub(super) struct Owner {
    pid: u32,
    start: u64,
}

/// Bind an adapter invocation to a live process, even across PID reuse.
pub(super) fn owner(pid: &str) -> Result<Owner, String> {
    let pid = pid.parse().map_err(|_| "invalid dispatch owner PID")?;
    owner_at(pid)
}

pub(super) fn owner_at(pid: u32) -> Result<Owner, String> {
    let start = process_start(pid).ok_or("cannot identify the dispatch owner process")?;
    Ok(Owner { pid, start })
}

#[cfg(target_os = "linux")]
fn process_start(pid: u32) -> Option<u64> {
    pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid)
}

#[cfg(windows)]
fn process_start(pid: u32) -> Option<u64> {
    pg_worker_core::run::group_windows::creation_time(pid)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn process_start(_: u32) -> Option<u64> {
    None
}

/// Require positive evidence before replacing the owner's dispatch claim.
pub(super) fn owner_gone(owner: Owner) -> bool {
    #[cfg(unix)]
    {
        pg_spawnd::unix_process::pid_gone(owner.pid, Some(owner.start))
    }
    #[cfg(windows)]
    {
        use pg_worker_core::slots::{GroupLiveness, JobLiveness, ProcessState};
        JobLiveness.process_state(owner.pid, owner.start) == ProcessState::Dead
    }
    #[cfg(not(any(unix, windows)))]
    false
}

#[cfg(target_os = "linux")]
fn parent_pid(child: Owner) -> Option<u32> {
    pg_worker_core::run::group_unix::proc_parent(Path::new("/proc"), child.pid, child.start)
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn parent_pid(child: Owner) -> Option<u32> {
    pg_worker_core::orphan_keepalives::process_parent(child.pid, child.start)
}

#[cfg(not(any(target_os = "linux", all(windows, target_arch = "x86_64"))))]
fn parent_pid(_: Owner) -> Option<u32> {
    None
}

/// Match both process generations when a reservation crosses a process boundary.
pub(super) fn direct_child(parent: Owner, child: Owner) -> bool {
    parent.start <= child.start
        && parent_pid(child) == Some(parent.pid)
        && process_start(parent.pid) == Some(parent.start)
        && !owner_gone(parent)
}
