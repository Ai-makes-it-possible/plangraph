//! Unit health as a release receipt reads it on its own host.
use super::*;
use crate::deploy_manifest::stamp::git;
use std::{
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};

const MANIFEST: &str = r#"
[[unit]]
name = "job"
files = ["job.service", "job.timer"]
hosts = ["all"]
first_run = "check"
[[unit]]
name = "daemon"
files = ["daemon.service", "daemon-alert.service"]
enable = "daemon.service"
hosts = ["all"]
first_run = "check"
[[unit]]
name = "gone"
files = ["gone.service"]
hosts = ["all"]
first_run = "check"
"#;

/// Installation time of every fragment, and systemd's spelling of times around it.
const INSTALLED: u64 = 1_767_225_600;
const BEFORE: &str = "Wed 2025-12-31 23:59:00 UTC";
const AFTER: &str = "Thu 2026-01-01 00:01:00 UTC";

struct Host {
    root: tempfile::TempDir,
    head: String,
    shown: Vec<(String, String)>,
}

impl Sys for Host {
    fn run(&self, argv: &[&str]) -> Result<(bool, String), String> {
        assert_eq!(argv[..3], ["env", "TZ=UTC", "systemctl"]);
        let blocks: Vec<_> = argv
            .iter()
            .filter_map(|arg| self.shown.iter().find(|(name, _)| name == arg))
            .map(|(name, props)| format!("Id={name}\n{props}"))
            .collect();
        Ok((true, blocks.join("\n\n")))
    }

    fn home(&self) -> PathBuf {
        self.root.path().to_owned()
    }
}

impl Host {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
        fs::write(repo.join("deploy/manifest.toml"), MANIFEST).unwrap();
        for name in [
            "job.service",
            "job.timer",
            "daemon-alert.service",
            "gone.service",
        ] {
            fs::write(repo.join("deploy/systemd").join(name), name).unwrap();
        }
        fs::write(
            repo.join("deploy/systemd/daemon.service"),
            "[Unit]\nOnFailure=daemon-alert.service\n",
        )
        .unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=f",
                "-c",
                "user.email=f@example.invalid",
                "commit",
                "-qm",
                "u",
            ],
        ] {
            git(&repo, &args).unwrap();
        }
        let head = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        Self {
            root,
            head,
            shown: Vec::new(),
        }
    }

    /// Install the release's definition and report `state` for it.
    fn show(&mut self, name: &str, state: &str) {
        let fragment = self.root.path().join(name);
        pg_worker_core::executable_test_support::write_executable(
            &fragment,
            fs::read(self.root.path().join("repo/deploy/systemd").join(name)).unwrap(),
        );
        fs::File::options()
            .write(true)
            .open(&fragment)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(INSTALLED))
            .unwrap();
        self.shown.retain(|(shown, _)| shown != name);
        self.shown.push((
            name.into(),
            format!(
                "LoadState=loaded\nNeedDaemonReload=no\nFragmentPath={}\n{state}",
                fragment.display()
            ),
        ));
    }

    fn health(&self, unit: &str) -> (String, bool) {
        let health = observe(&self.root.path().join("repo"), &self.head, self);
        (health[unit].state.clone(), health[unit].on)
    }
}

fn run(start: &str, result: &str, active: &str) -> String {
    format!("Type=oneshot\nUnitFileState=static\nActiveState={active}\nResult={result}\nExecMainStartTimestamp={start}\nExecMainExitTimestamp={start}\n")
}

#[test]
fn a_timer_driven_service_is_healthy_after_a_good_run_of_the_installed_definition() {
    let mut host = Host::new();
    host.show("job.timer", "UnitFileState=enabled\nActiveState=active\n");
    host.show("job.service", &run(AFTER, "success", "inactive"));
    assert_eq!(host.health("job.service"), ("ok".into(), true));
    assert_eq!(host.health("job.timer"), ("ok".into(), true));
    host.show("job.service", &run(BEFORE, "success", "inactive"));
    assert_eq!(host.health("job.service").0, "not_run");
    host.show("job.service", &run("", "success", "inactive"));
    assert_eq!(host.health("job.service").0, "not_run");
    host.show("job.service", &run(AFTER, "exit-code", "failed"));
    assert_eq!(host.health("job.service").0, "failed");
    host.show("job.service", &run(AFTER, "success", "inactive"));
    host.show(
        "job.timer",
        "UnitFileState=disabled\nActiveState=inactive\n",
    );
    assert_eq!(host.health("job.service"), ("timer_inactive".into(), false));
    assert_eq!(host.health("job.timer"), ("inactive".into(), false));
}

#[test]
fn a_service_must_be_active_and_a_failure_handler_only_current_and_not_failed() {
    let mut host = Host::new();
    host.show(
        "daemon.service",
        "Type=simple\nUnitFileState=enabled\nActiveState=active\n",
    );
    host.show("daemon-alert.service", &run("", "success", "inactive"));
    assert_eq!(host.health("daemon.service"), ("ok".into(), true));
    assert_eq!(host.health("daemon-alert.service"), ("ok".into(), false));
    host.show(
        "daemon.service",
        "Type=simple\nUnitFileState=disabled\nActiveState=inactive\n",
    );
    assert_eq!(host.health("daemon.service"), ("inactive".into(), false));
}

#[test]
fn a_definition_other_than_the_release_or_an_absent_unit_proves_nothing() {
    let mut host = Host::new();
    host.show("daemon.service", "Type=simple\nActiveState=active\n");
    fs::write(host.root.path().join("daemon.service"), "older").unwrap();
    assert_eq!(host.health("daemon.service").0, "stale");
    host.shown.push((
        "gone.service".into(),
        "LoadState=not-found\nActiveState=inactive\n".into(),
    ));
    assert_eq!(host.health("gone.service").0, "missing");
    assert_eq!(host.health("job.service").0, "unknown");
}
