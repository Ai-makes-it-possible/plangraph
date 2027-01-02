//! Read-only readiness for owner answer notices.
use super::Config;
use crate::pass::folder::{self, Folder};
use pg_worker_core::turn_budget::safe_name;
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(crate) const NOTICE_COMPONENT: &str = "pg-owner-web";
// Only a completed wait writes this mark. Delivery itself appends to events.
const SEEN: &str = "seen";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Unset,
    Unreadable,
    Unwritable,
    NoRole,
    UnknownOverseer,
    Ready,
}

impl Status {
    /// Report only the affected setting and what is wrong with it.
    fn message(self) -> &'static str {
        match self {
            Self::Unset => "pass_dir is not set",
            Self::Unreadable => "pass_dir does not exist or cannot be read",
            Self::Unwritable => "pass_dir cannot be written",
            Self::NoRole => "pass_dir has no known role",
            Self::UnknownOverseer => "overseer_role is not known",
            Self::Ready => "ready",
        }
    }

    /// Log the initial result and transitions, including recovery.
    pub(super) fn note(self, previous: &mut Option<Self>) {
        if previous.replace(self) != Some(self) {
            let _ = writeln!(
                io::stderr().lock(),
                "owner-web: notice delivery: {}",
                self.message()
            );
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

/// Check the access append needs for an existing events file, without creating or writing it.
fn events_writable(folder: &Folder, role: &str) -> bool {
    let events = folder.file(role, "events");
    match folder::open(OpenOptions::new().read(true).append(true), &events) {
        Ok(_) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// Inspect the configured pass folder for a session's completed wait and append access.
pub(super) fn status(pass_dir: Option<&Path>, overseer_role: &str) -> Status {
    let Some(path) = pass_dir else {
        return Status::Unset;
    };
    if !allows(path, libc::R_OK | libc::X_OK) {
        return Status::Unreadable;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return Status::Unreadable;
    };
    if !allows(path, libc::W_OK) {
        return Status::Unwritable;
    }
    let folder = Folder(path.to_path_buf());
    let overseer_mark = folder.file(overseer_role, SEEN);
    let mut status = Status::NoRole;
    for entry in entries {
        let Ok(entry) = entry else {
            return Status::Unreadable;
        };
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(role, kind)| kind == SEEN && safe_name(role))
        {
            continue;
        };
        match entry.file_type() {
            Ok(kind) if kind.is_file() => {}
            Ok(_) => continue,
            Err(_) => return Status::Unreadable,
        }
        if Some(name.as_os_str()) == overseer_mark.file_name() {
            return if events_writable(&folder, overseer_role) {
                Status::Ready
            } else {
                Status::Unwritable
            };
        }
        status = Status::UnknownOverseer;
    }
    status
}

/// Setup checks the installed settings and reports a single readiness result.
pub(crate) fn check_notices(home: &Path) -> (i32, Vec<String>) {
    let row = |message: &str| vec![format!("{NOTICE_COMPONENT} {message}")];
    let config = Config::load_for_setup(home).and_then(|config| {
        config.check_proxy_uid()?;
        Ok(config)
    });
    match config {
        Ok(config) => {
            let status = status(config.pass_dir.as_deref(), &config.overseer_role);
            (i32::from(status != Status::Ready), row(status.message()))
        }
        Err(error) => (2, row(&error)),
    }
}
