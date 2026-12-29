//! Shared readiness checks for owner answer notices and setup.
use super::Config;
use crate::pass::folder::Folder;
use std::{collections::BTreeMap, path::Path};

pub(crate) const COMPONENT: &str = "pg-owner-web";

const MESSAGES: [(&str, &str); 2] = [
    (
        "pass_dir has no waiting or previously seen role",
        "pass_dir now has a waiting or previously seen role",
    ),
    (
        "overseer_role is unknown in pass_dir",
        "overseer_role is now known in pass_dir",
    ),
];

#[derive(Clone, Copy, Default)]
pub(super) struct Findings([bool; 2]);

impl Findings {
    /// Check for a usable listener and a known overseer through the pass folder.
    pub(super) fn read(folder: &Folder, overseer: &str) -> Self {
        let overseer_known = folder.knows(overseer);
        Self([!overseer_known && !folder.has_listener(), !overseer_known])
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
pub(crate) fn check(home: &Path, env: &BTreeMap<String, String>) -> (i32, Vec<String>) {
    let config = match Config::read_settings(&Config::settings_path(home, env), home) {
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
    use std::fs;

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
        assert_eq!(scan().changes_since(empty).count(), 0);
        let writer = fs::File::create(folder.file("writer-2", "lock")).unwrap();
        assert_eq!(scan().changes_since(empty).count(), 0);
        writer.try_lock().unwrap();
        let missing_overseer = scan();
        assert_eq!(
            missing_overseer.changes_since(empty).collect::<Vec<_>>(),
            ["pass_dir now has a waiting or previously seen role"]
        );
        let lead = fs::File::create(folder.file("lead", "lock")).unwrap();
        lead.try_lock().unwrap();
        let events = folder.file("lead", "events");
        std::os::unix::fs::symlink(folder.file("writer-2", "events"), &events).unwrap();
        assert_eq!(scan().changes_since(missing_overseer).count(), 0);
        fs::remove_file(events).unwrap();
        let ready = scan();
        assert_eq!(
            ready.changes_since(missing_overseer).collect::<Vec<_>>(),
            ["overseer_role is now known in pass_dir"]
        );
        assert_eq!(ready.changes_since(Findings::default()).count(), 0);
        drop(lead);
        assert_eq!(
            scan().changes_since(ready).collect::<Vec<_>>(),
            ["overseer_role is unknown in pass_dir"]
        );
    }
}
