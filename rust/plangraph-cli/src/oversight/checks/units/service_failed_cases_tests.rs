//! Failed units in the forms that hosts have shown them.
use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;
use std::path::Path;

/// A host whose user manager answers `failed` and lists `units`.
fn host(failed: &str, units: &str) -> FakeProbe {
    let mut probe = FakeProbe::default();
    for (manager, failed, units) in [("--user", failed, units), ("--system", "", "")] {
        probe.commands.insert(
            format!("systemctl {manager} --failed --plain --no-legend --no-pager"),
            (0, failed.into()),
        );
        probe.commands.insert(
            format!("systemctl {manager} list-units --all --plain --no-legend --no-pager"),
            (0, units.into()),
        );
    }
    probe
}

/// The alarm lines of a host that holds `role` and whose home is `home`.
fn alarms(probe: &FakeProbe, role: &str, home: &Path) -> Vec<String> {
    let roles = BTreeSet::from([role.to_owned()]);
    let ctx = Context {
        check: &Check::test(ID, 300),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe,
        env: &Default::default(),
        home,
        host: "fixture",
        roles: &roles,
        prior: Value::Null,
        now: 1000,
        heartbeat_age: None,
    };
    let observation = evaluate(&ctx).unwrap();
    assert!(observation.complete, "{:?}", observation.blind);
    observation.signals.into_iter().map(|s| s.summary).collect()
}

/// systemd keeps the failed state of a unit whose file is gone; it is named all the same.
#[test]
fn a_failed_unit_whose_file_is_gone_is_named() {
    let probe = host(
        "pg-snapshot-pull.service not-found failed failed pg-snapshot-pull.service\n",
        "",
    );
    assert_eq!(
        alarms(&probe, "worker", Path::new("/fixture")),
        ["pg-snapshot-pull.service failed: cause not read"]
    );
}

/// A dump service that ended with exit 2 is named with systemd's result and that number.
#[test]
fn a_unit_that_ended_with_an_exit_code_is_named() {
    let mut probe = host(
        "pg-keeper-backup.service loaded failed failed Keeper dump\n",
        "",
    );
    probe.commands.insert(
        "systemctl --user show pg-keeper-backup.service --property=Result --property=ExecMainCode --property=ExecMainStatus".into(),
        (0, "Result=exit-code\nExecMainCode=1\nExecMainStatus=2\n".into()),
    );
    assert_eq!(
        alarms(&probe, "keeper", Path::new("/fixture")),
        ["pg-keeper-backup.service failed: result exit-code, exit status 2"]
    );
}

/// An owner who holds the merge close stops its timer; its service did not fail.
#[test]
fn a_service_whose_timer_the_owner_holds_is_not_named() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("merge-close.off"), "").unwrap();
    let probe = host(
        "",
        "pg-merge-close.timer loaded inactive dead Merge close\n\
         pg-merge-close.service loaded inactive dead Merge close\n",
    );
    assert!(alarms(&probe, "keeper", home.path()).is_empty());
}
