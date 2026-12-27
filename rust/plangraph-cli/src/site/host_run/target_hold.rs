//! Serialize host-run command lists that use the same destination Cargo target.

use chrono::{SecondsFormat, Utc};
use pg_worker_core::{cargo_lease_wait, lockfile, run::record_io};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub(super) const WAIT_ENV: &str = "PLANGRAPH_HOST_RUN_TARGET_WAIT_SECS";
const WAIT_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
const WAIT_UPDATE: Duration = Duration::from_secs(2 * 60);
pub(super) const HOLD_FD: i32 = 9;

#[derive(Deserialize, Serialize)]
struct Holder {
    pid: u32,
    head: String,
    started: String,
}

/// Validate a shorter destination wait, with zero allowing one acquisition attempt.
fn wait_limit() -> Result<Duration, String> {
    match std::env::var(WAIT_ENV) {
        Err(std::env::VarError::NotPresent) => Ok(WAIT_LIMIT),
        value => value
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .map(Duration::from_secs)
            .filter(|&duration| duration <= WAIT_LIMIT)
            .ok_or_else(|| {
                format!(
                    "{WAIT_ENV} must be whole seconds from 0 to {}",
                    WAIT_LIMIT.as_secs()
                )
            }),
    }
}

/// Put the lock and its diagnostic record beside the target, where Cargo cannot clean them.
fn sidecar(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

/// Read the record for the live OS holder, which can briefly be absent during handoff.
fn describe_holder(lock: &Path, info: &Path) -> String {
    if let Some(holder) = fs::read(info)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Holder>(&bytes).ok())
    {
        #[cfg(target_os = "linux")]
        if !lockfile::held_by(lock, holder.pid) {
            return "host-run target is held (holder details pending)".into();
        }
        return format!(
            "host-run commit={} started={} pid={}",
            holder.head, holder.started, holder.pid
        );
    }
    let _ = lock;
    "host-run target is held (holder details pending)".into()
}

/// Acquire the run-only lock on the destination, then hand it to Bash for the whole payload.
pub(in crate::site) fn hold_target(head: &str, log: &str) -> Result<i32, String> {
    let bound = wait_limit()?;
    let target = PathBuf::from(
        std::env::var_os("CARGO_TARGET_DIR").ok_or("host-run build target is missing")?,
    );
    fs::create_dir_all(&target).map_err(|error| error.to_string())?;
    let target = target.canonicalize().map_err(|error| error.to_string())?;
    if target.file_name().is_none() {
        return Err("host-run build target cannot be a filesystem root".into());
    }
    let lock = sidecar(&target, ".plangraph-host-run-lock");
    let info = sidecar(&target, ".plangraph-host-run-holder");
    let mut last = None::<(String, Instant)>;
    let guard = cargo_lease_wait::wait_for_lease_describing(
        bound,
        || {
            #[cfg(unix)]
            if std::env::var_os(super::CONNECTED).is_some() && super::client_disconnected() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "client disconnected",
                ));
            }
            match lockfile::lock_private(&lock, Duration::ZERO) {
                Ok(guard) => Ok(guard),
                Err(lockfile::LockError::Timeout) => Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "host-run target is busy",
                )),
                Err(lockfile::LockError::Io(error)) => Err(error),
            }
        },
        || describe_holder(&lock, &info),
        |holder| {
            if last
                .as_ref()
                .is_none_or(|(prior, since)| prior != holder || since.elapsed() >= WAIT_UPDATE)
            {
                eprintln!("{}", cargo_lease_wait::waiting_message("host-run", holder));
                last = Some((holder.into(), Instant::now()));
            }
            Ok(())
        },
    )
    .map_err(|error| error.to_string())?;
    let holder = Holder {
        pid: std::process::id(),
        head: head.into(),
        started: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
    };
    let row = serde_json::to_vec(&holder).map_err(|error| error.to_string())?;
    record_io::atomic_write_private(&info, &row).map_err(|error| error.to_string())?;
    let mut command = Command::new("bash");
    command.args(["-s", "--", log]);
    run_locked(&mut command, guard).map_err(|error| error.to_string())
}

/// Replace the holder with the command-list shell while keeping the same locked file open.
#[cfg(unix)]
fn run_locked(command: &mut Command, guard: lockfile::LockGuard) -> io::Result<i32> {
    use std::os::{
        fd::{AsFd, AsRawFd},
        unix::process::CommandExt,
    };
    let fd = guard.as_fd().as_raw_fd();
    // SAFETY: exec keeps guard alive through this callback. Only async-signal-safe calls run here.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(fd, HOLD_FD) < 0 || libc::fcntl(HOLD_FD, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Err(command.exec())
}

/// Keep the Windows lock on the launcher and supervise the payload in its kill-on-close job.
#[cfg(not(unix))]
fn run_locked(command: &mut Command, _guard: lockfile::LockGuard) -> io::Result<i32> {
    pg_worker_core::stall::status_with_cancel(command, || false)
        .map(|status| status.code().unwrap_or(1))
}

/// Keep the hold in the step supervisor and close it on exec of the user's command.
#[cfg(unix)]
pub(super) fn step_owner(value: &str) -> Result<libc::pid_t, String> {
    let owner = value
        .parse()
        .map_err(|_| "host-run target holder pid is invalid")?;
    // SAFETY: fcntl affects only this process's inherited descriptor.
    if unsafe { libc::fcntl(HOLD_FD, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(format!(
            "host-run target lock descriptor: {}",
            io::Error::last_os_error()
        ));
    }
    if owner_gone(owner) {
        return Err("host-run target holder exited".into());
    }
    Ok(owner)
}

/// Detect a killed holder so an orphaned step stops its group before releasing the hold.
#[cfg(unix)]
pub(super) fn owner_gone(owner: libc::pid_t) -> bool {
    // SAFETY: getppid has no arguments or memory effects.
    unsafe { libc::getppid() != owner }
}
