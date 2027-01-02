//! Read-only readiness for owner answer notices.
use super::Config;
use crate::pass::folder::Folder;
use std::io::{self, Write};
use std::path::Path;

pub(crate) const NOTICE_COMPONENT: &str = "pg-owner-web";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Unset,
    Unreadable,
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

/// Inspect the configured pass folder using the delivery service's role predicate.
pub(super) fn status(pass_dir: Option<&Path>, overseer_role: &str) -> Status {
    let Some(path) = pass_dir else {
        return Status::Unset;
    };
    let Ok(entries) = std::fs::read_dir(path) else {
        return Status::Unreadable;
    };
    let folder = Folder(path.to_path_buf());
    for entry in entries {
        let Ok(entry) = entry else {
            return Status::Unreadable;
        };
        let name = entry.file_name();
        let role = name
            .to_str()
            .and_then(|name| name.rsplit_once('.'))
            .map(|(role, _)| role);
        if role.is_some_and(|role| folder.knows(role)) {
            return if folder.knows(overseer_role) {
                Status::Ready
            } else {
                Status::UnknownOverseer
            };
        }
    }
    Status::NoRole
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
