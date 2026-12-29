//! Shared readiness checks for owner answer notices and setup.
use super::Config;
use crate::pass::folder::Folder;
use pg_worker_core::{host_projection::config_dir, turn_budget::safe_name};
use std::{fs, path::Path};

pub(crate) const COMPONENT: &str = "pg-owner-web";

const MESSAGES: [(&str, &str); 2] = [
    (
        "pass_dir has no role events file",
        "pass_dir now has a role events file",
    ),
    (
        "overseer_role is unknown in pass_dir",
        "overseer_role is now known in pass_dir",
    ),
];

#[derive(Clone, Copy, Default)]
pub(super) struct Findings([bool; 2]);

impl Findings {
    /// Check for a usable events file and a known overseer through the pass folder.
    pub(super) fn read(folder: &Folder, overseer: &str) -> Self {
        let events = fs::read_dir(&folder.0)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_suffix(".events"))
                    .is_some_and(|role| safe_name(role) && entry.path().is_file())
            });
        Self([!events, !folder.knows(overseer)])
    }

    /// Say each change once, including recovery, without exposing configured values.
    pub(super) fn changes_since(self, previous: Self) -> impl Iterator<Item = &'static str> {
        self.0.into_iter().zip(previous.0).zip(MESSAGES).filter_map(
            |((now, before), (issue, resolved))| {
                (now != before).then_some(if now { issue } else { resolved })
            },
        )
    }
}

/// Inspect the installed owner settings and report notice readiness without opening the token.
pub(crate) fn check(home: &Path) -> (i32, Vec<String>) {
    let config = match Config::read_settings(&config_dir(home).join("owner-web.toml"), home) {
        Ok(config) => config,
        Err(issue) => return (1, vec![format!("{COMPONENT} {issue}")]),
    };
    let folder = Folder(config.notice_folder(home));
    let findings = Findings::read(&folder, &config.overseer_role);
    let rows: Vec<_> = findings
        .changes_since(Findings::default())
        .map(|issue| format!("{COMPONENT} {issue}"))
        .collect();
    if rows.is_empty() {
        (0, vec![format!("{COMPONENT} notice delivery ready")])
    } else {
        (1, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once per change, including a recovered folder followed by a new loss.
    #[test]
    fn notice_findings_log_once_per_change() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder(dir.path().to_owned());
        let scan = || Findings::read(&folder, "lead");
        let empty = scan();
        assert_eq!(empty.changes_since(Findings::default()).count(), 2);
        assert_eq!(scan().changes_since(empty).count(), 0);
        fs::create_dir(folder.file("writer", "events")).unwrap();
        assert_eq!(scan().changes_since(empty).count(), 0);
        fs::write(folder.file("writer-2", "events"), "").unwrap();
        let missing_overseer = scan();
        assert_eq!(
            missing_overseer.changes_since(empty).collect::<Vec<_>>(),
            ["pass_dir now has a role events file"]
        );
        fs::write(folder.file("lead", "lock"), "").unwrap();
        let ready = scan();
        assert_eq!(
            ready.changes_since(missing_overseer).collect::<Vec<_>>(),
            ["overseer_role is now known in pass_dir"]
        );
        assert_eq!(ready.changes_since(Findings::default()).count(), 0);
        fs::remove_file(folder.file("lead", "lock")).unwrap();
        assert_eq!(
            scan().changes_since(ready).collect::<Vec<_>>(),
            ["overseer_role is unknown in pass_dir"]
        );
    }
}
