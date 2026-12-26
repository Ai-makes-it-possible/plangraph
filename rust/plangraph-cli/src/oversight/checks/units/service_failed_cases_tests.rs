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
        "systemctl --user show pg-keeper-backup.service --property=Result --property=ExecMainCode --property=ExecMainStatus --property=InvocationID".into(),
        (0, "Result=exit-code\nExecMainCode=1\nExecMainStatus=2\n".into()),
    );
    assert_eq!(
        alarms(&probe, "keeper", Path::new("/fixture")),
        ["pg-keeper-backup.service failed: result exit-code, exit status 2; journal not read"]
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

/// Only the failed invocation's own journal can supply its error.
#[test]
fn failed_unit_carries_bounded_redacted_journal_error_or_the_read_gap() {
    let mut probe = host(
        "pg-keeper-backup.service loaded failed failed Keeper dump\n",
        "",
    );
    let show = "systemctl --user show pg-keeper-backup.service --property=Result --property=ExecMainCode --property=ExecMainStatus --property=InvocationID";
    let invocation = format!("{:032x}", 2);
    probe.commands.insert(
        show.into(),
        (
            0,
            format!(
                "Result=exit-code\nExecMainCode=1\nExecMainStatus=2\nInvocationID={invocation}\n"
            ),
        ),
    );
    let journal = format!(
        "journalctl --user --no-pager --quiet --output=json --all --output-fields=MESSAGE,PRIORITY --lines=64 _SYSTEMD_INVOCATION_ID={invocation} _SYSTEMD_USER_UNIT=pg-keeper-backup.service"
    );
    let gap = alarms(&probe, "keeper", Path::new("/fixture"));
    assert!(gap[0].contains("journal not read"), "{gap:?}");
    let old = json!({"MESSAGE":"old failure", "PRIORITY":"3"});
    let latest = json!({"MESSAGE":format!("keeper-backup: token=\"fixtureSecret\"; {} end of error", "disk write ".repeat(500)), "PRIORITY":"6"});
    let info = json!({"MESSAGE":"a later informational line", "PRIORITY":"6"});
    let unreadable = json!({"MESSAGE":[27, 65], "PRIORITY":null});
    probe.commands.insert(
        journal,
        (0, format!("{old}\n{latest}\n{info}\n{unreadable}\n")),
    );
    let found = alarms(&probe, "keeper", Path::new("/fixture"));
    let line = &found[0];
    assert!(
        line.contains("exit status 2") && line.contains(pg_worker_core::redact::REDACTED),
        "{line}"
    );
    assert!(
        !line.contains("fixtureSecret")
            && !line.contains("old failure")
            && !line.contains("informational"),
        "{line}"
    );
    let (_, error) = line.split_once("; ").unwrap();
    assert!(error.contains("disk write"), "{line}");
    assert!(!error.contains("end of error"), "{line}");
    assert_eq!(error.chars().count(), 120);
}

/// A system journal must prove access before an invocation query can supply its error.
#[test]
fn system_journal_requires_access_and_filters_to_the_failed_unit() {
    let mut probe = FakeProbe::default();
    let invocation = format!("{:032x}", 3);
    let unit = "pg-merge-close.service";
    let query = format!(
        "journalctl --system --no-pager --quiet --output=json --all --output-fields=MESSAGE,PRIORITY --lines=64 _SYSTEMD_INVOCATION_ID={invocation} _SYSTEMD_UNIT={unit}"
    );
    probe.commands.insert(
        query,
        (
            0,
            json!({"MESSAGE":"merge-close: keeper failed", "PRIORITY":"6"}).to_string(),
        ),
    );
    let read = |probe: &FakeProbe| {
        last_error(
            probe,
            Scope::System,
            unit,
            &invocation,
            Duration::from_secs(1),
        )
    };
    assert_eq!(read(&probe), None);
    probe.commands.insert(
        "journalctl --system -q -n 1 _PID=1".into(),
        (0, "system journal present".into()),
    );
    assert_eq!(
        read(&probe),
        Some(Some("merge-close: keeper failed".into()))
    );
}
