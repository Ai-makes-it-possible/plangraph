//! Failed units in the forms that hosts have shown them.
use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;
use std::path::Path;

const ID_RUN: &str = "fedcba9876543210fedcba9876543210";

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

/// Answer the cause of `unit` with the program's line and then systemd's.
fn journal(probe: &mut FakeProbe, unit: &str, own: &str) {
    probe.commands.insert(
        format!("systemctl --user show {unit} --property=InvocationID --value"),
        (0, format!("{ID_RUN}\n")),
    );
    let rows = [
        json!({"MESSAGE": own, "SYSLOG_IDENTIFIER": "program"}),
        json!({"MESSAGE": "Main process exited, code=exited, status=2/INVALIDARGUMENT",
               "SYSLOG_IDENTIFIER": "systemd"}),
    ];
    probe.commands.insert(
        format!("journalctl --user _SYSTEMD_INVOCATION_ID={ID_RUN} + INVOCATION_ID={ID_RUN} + USER_INVOCATION_ID={ID_RUN} -n 30 --output=json --output-fields=MESSAGE,SYSLOG_IDENTIFIER --no-pager"),
        (0, format!("{}\n{}\n", rows[0], rows[1])),
    );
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

/// A dump service that ended with exit 2 is named with the program's own line.
#[test]
fn a_unit_that_ended_with_an_exit_code_is_named() {
    let mut probe = host(
        "pg-keeper-backup.service loaded failed failed Keeper dump\n",
        "",
    );
    journal(
        &mut probe,
        "pg-keeper-backup.service",
        "error: unexpected argument '--copy' found",
    );
    assert_eq!(
        alarms(&probe, "keeper", Path::new("/fixture")),
        ["pg-keeper-backup.service failed: error: unexpected argument '--copy' found"]
    );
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
