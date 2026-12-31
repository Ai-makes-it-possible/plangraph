//! Shared readiness checks for owner answer notices and setup.
use super::config::SettingsError;
use super::deliver::History;
use super::Config;
use crate::pass::folder::Folder;
use std::{collections::BTreeMap, path::Path};

pub(crate) const COMPONENT: &str = "pg-owner-web";

const MESSAGES: [(&str, &str); 4] = [
    (
        "pass_dir has no waiting or previously seen role",
        "pass_dir now has a waiting or previously seen role",
    ),
    (
        "overseer_role is unknown in pass_dir",
        "overseer_role is now known in pass_dir",
    ),
    (
        "overseer_role has no writable notice destination in pass_dir",
        "overseer_role now has a writable notice destination in pass_dir",
    ),
    (
        "notice delivery state is unusable",
        "notice delivery state is now usable",
    ),
];

#[derive(Clone, Copy, Default)]
pub(super) struct Findings([bool; 4]);

impl Findings {
    /// Check registration and the writable files that a delivery would use.
    pub(super) fn read(folder: &Folder, overseer: &str, history: &History) -> Self {
        let history_ready = history.ready(folder);
        let destination_usable = folder.can_append(overseer);
        let overseer_known = folder.listening(overseer);
        let overseer_usable = overseer_known && destination_usable;
        Self([
            !overseer_usable && !folder.has_other_listener(overseer),
            !overseer_known,
            overseer_known && !overseer_usable,
            !history_ready,
        ])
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
    let config = match Config::read_settings_in(&Config::settings_path(home, env), home, env) {
        Ok(config) => config,
        Err(issue) => {
            let code = if matches!(issue, SettingsError::Missing) {
                1
            } else {
                2
            };
            return (code, vec![format!("{COMPONENT} {}", issue.message())]);
        }
    };
    let folder = Folder(config.notice_folder(home));
    let findings = Findings::read(&folder, &config.overseer_role, &History::new(&config));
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
#[path = "notice_tests.rs"]
mod readiness_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::OpenOptionsExt;

    /// Once per change, including a recovered folder followed by a new loss.
    #[test]
    fn notice_findings_log_once_per_change() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder(dir.path().to_owned());
        let history = History::fixture(dir.path().join("cutoff.json"), &folder);
        let scan = || Findings::read(&folder, "lead", &history);
        let empty = scan();
        assert_eq!(empty.changes_since(Findings::default()).count(), 2);
        assert_eq!(scan().changes_since(empty).count(), 0);
        fs::create_dir(folder.file("writer", "events")).unwrap();
        assert_eq!(scan().changes_since(empty).count(), 0);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(folder.file("writer-2", "events"))
            .unwrap();
        assert_eq!(scan().changes_since(empty).count(), 0);
        fs::write(folder.file("writer-2", "lock"), "").unwrap();
        assert_eq!(scan().changes_since(empty).count(), 0);
        fs::write(folder.file("writer-2", "seen"), "0\n").unwrap();
        let missing_overseer = scan();
        assert_eq!(
            missing_overseer.changes_since(empty).collect::<Vec<_>>(),
            ["pass_dir now has a waiting or previously seen role"]
        );
        fs::write(folder.file("lead", "lock"), "").unwrap();
        let events = folder.file("lead", "events");
        std::os::unix::fs::symlink(folder.file("writer-2", "events"), &events).unwrap();
        assert_eq!(scan().changes_since(missing_overseer).count(), 0);
        fs::write(folder.file("lead", "seen"), "0\n").unwrap();
        if cfg!(target_os = "linux") {
            assert_eq!(scan().changes_since(missing_overseer).count(), 0);
        }
        let lock = fs::File::open(folder.file("lead", "lock")).unwrap();
        lock.try_lock().unwrap();
        let blocked = scan();
        assert_eq!(
            blocked.changes_since(missing_overseer).collect::<Vec<_>>(),
            [
                "overseer_role is now known in pass_dir",
                "overseer_role has no writable notice destination in pass_dir",
            ]
        );
        fs::remove_file(events).unwrap();
        let ready = scan();
        assert_eq!(
            ready.changes_since(blocked).collect::<Vec<_>>(),
            ["overseer_role now has a writable notice destination in pass_dir"]
        );
        assert_eq!(ready.changes_since(Findings::default()).count(), 0);
        fs::remove_file(folder.file("lead", "seen")).unwrap();
        lock.unlock().unwrap();
        assert_eq!(
            scan().changes_since(ready).collect::<Vec<_>>(),
            ["overseer_role is unknown in pass_dir"]
        );
    }

    /// A pass wait tries its lock once, so a check beside it must never hold that lock.
    #[test]
    fn notice_check_never_takes_the_lock_of_a_wait() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder(dir.path().to_owned());
        let lock = fs::File::create(folder.file("lead", "lock")).unwrap();
        let history = History::fixture(dir.path().join("cutoff.json"), &folder);
        let scan = || Findings::read(&folder, "lead", &history).0;
        let idle = [true, true, false, false];
        let ready = [false; 4];
        assert_eq!(scan(), idle);
        lock.try_lock().unwrap();
        if cfg!(target_os = "linux") {
            assert_eq!(scan(), ready);
        }
        lock.unlock().unwrap();
        std::thread::scope(|scope| {
            let checks = scope.spawn(|| {
                for _ in 0..20_000 {
                    let found = scan();
                    assert!(found == idle || found == ready, "{found:?}");
                }
            });
            while !checks.is_finished() {
                lock.try_lock().expect("the check holds the lock");
                lock.unlock().unwrap();
            }
        });
        assert_eq!(scan(), idle);
    }
}
