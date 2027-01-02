//! Read-only readiness for owner answer notices.
use super::{deliver, Config};
use crate::atomic;
use crate::pass::folder::{self, Folder, SEEN};
use chrono::{DateTime, SecondsFormat, Utc};
use pg_worker_core::turn_budget::safe_name;
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(crate) const NOTICE_COMPONENT: &str = "pg-owner-web";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Unknown(&'static str),
    Ended(DateTime<Utc>),
    Ready,
}

impl Status {
    /// Report the affected setting or the time of the last completed wait.
    fn message(self) -> String {
        match self {
            Self::Unknown(reason) => format!("unknown: {reason}"),
            Self::Ended(at) => format!(
                "unknown: last wait ended at {}, none runs now",
                at.to_rfc3339_opts(SecondsFormat::Secs, true)
            ),
            Self::Ready => "ready".into(),
        }
    }

    /// Record a transition and render just the transitions for the service journal.
    fn transition(self, previous: &mut Option<Self>) -> Option<String> {
        (previous.replace(self) != Some(self)).then(|| self.message())
    }

    /// Log the initial result and transitions, including recovery.
    pub(super) fn note(self, previous: &mut Option<Self>) {
        if let Some(message) = self.transition(previous) {
            let _ = writeln!(io::stderr().lock(), "owner-web: notice delivery: {message}");
        }
    }
}

/// Ask the OS about directory access using the service's effective identity.
fn allows(path: &Path, mode: libc::c_int) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: path points to a NUL-terminated string for the duration of the call.
    unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), mode, libc::AT_EACCESS) == 0 }
}

/// Check notification I/O using the same file and lock access as the append and wait paths.
fn check_io(folder: &Folder, role: &str) -> Result<(), &'static str> {
    let events = folder.file(role, "events");
    atomic::check_lock_file(&events).map_err(|_| "ROLE.events.plangraph-lock is not usable")?;
    folder::check_append(&events).map_err(|_| "ROLE.events cannot be appended to")?;
    let urgent = folder.file(role, "urgent");
    atomic::check_lock_file(&urgent).map_err(|_| "ROLE.urgent.plangraph-lock is not usable")?;
    folder::check_append(&urgent).map_err(|_| "ROLE.urgent cannot be appended to")?;
    match folder::open(
        OpenOptions::new().read(true),
        &folder.file(role, "urgent.taken"),
    ) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err("ROLE.urgent.taken cannot be read"),
    }
    atomic::regular(&folder.file(role, SEEN)).map_err(|_| "ROLE.seen cannot be replaced")?;
    deliver::check_record(folder)
}

/// Inspect the explicit pass folder for usable notice files and a live wait.
pub(super) fn status(pass_dir: Option<&Path>, overseer_role: &str) -> Status {
    inspect(pass_dir, overseer_role).unwrap_or_else(Status::Unknown)
}

/// Inspect prerequisites before treating a held lock as evidence of readiness.
fn inspect(pass_dir: Option<&Path>, overseer_role: &str) -> Result<Status, &'static str> {
    const UNREADABLE: &str = "pass_dir does not exist or cannot be read";
    let path = pass_dir.ok_or("pass_dir is not set")?;
    if !allows(path, libc::R_OK | libc::X_OK) {
        return Err(UNREADABLE);
    }
    let entries = fs::read_dir(path).map_err(|_| UNREADABLE)?;
    if !allows(path, libc::W_OK) {
        return Err("pass_dir cannot be written");
    }

    let folder = Folder(path.to_path_buf());
    check_io(&folder, overseer_role)?;
    if folder
        .wait_running(overseer_role)
        .map_err(|_| "ROLE.lock is not usable")?
    {
        return Ok(Status::Ready);
    }
    let last_wait = folder
        .last_wait(overseer_role)
        .map_err(|_| "ROLE.seen is empty, malformed or unreadable")?;
    if let Some(at) = last_wait {
        return Ok(Status::Ended(at.into()));
    }
    for entry in entries {
        let name = entry.map_err(|_| UNREADABLE)?.file_name();
        if let Some((role, SEEN)) = name.to_str().and_then(|name| name.rsplit_once('.')) {
            if role != overseer_role
                && safe_name(role)
                && folder.last_wait(role).is_ok_and(|at| at.is_some())
            {
                return Err("overseer_role is not known");
            }
        }
    }
    Err("pass_dir has no known role")
}

/// Setup reports the resolved settings file and its readiness result.
pub(crate) fn check_notices(home: &Path) -> (i32, Vec<String>) {
    let env = match crate::env::configured_process() {
        Ok(env) => env,
        Err(error) => return (2, vec![format!("{NOTICE_COMPONENT} unknown: {error}")]),
    };
    let file = Config::settings_path(home, &env);
    let config = Config::load_for_setup(&file, home).and_then(|config| {
        config.check_proxy_uid()?;
        Ok(config)
    });
    let (code, message) = match config {
        Ok(config) => {
            let status = status(config.pass_dir.as_deref(), &config.overseer_role);
            (i32::from(status != Status::Ready), status.message())
        }
        Err(error) => (2, format!("unknown: {error}")),
    };
    (
        code,
        vec![format!("{NOTICE_COMPONENT} {message} (config {file:?})")],
    )
}

#[cfg(test)]
mod tests {
    use super::Status;

    /// A completed probe of the same restored state adds no duplicate journal entry.
    #[test]
    fn repeated_ready_probe_does_not_log_another_transition() {
        let mut previous = None;
        assert!(Status::Unknown("fixture folder")
            .transition(&mut previous)
            .is_some());
        assert_eq!(
            Status::Ready.transition(&mut previous).as_deref(),
            Some("ready")
        );
        assert_eq!(Status::Ready.transition(&mut previous), None);
    }
}
