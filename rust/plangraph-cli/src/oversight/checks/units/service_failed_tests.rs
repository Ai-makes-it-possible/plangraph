use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;

/// Run the check on a keeper host with the given reminder state.
fn run(probe: &FakeProbe, prior: Value, now: i64) -> Observation {
    let roles = BTreeSet::from(["keeper".to_owned()]);
    let ctx = Context {
        check: &Check::test(ID, 300),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &roles,
        prior,
        now,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

/// A keeper host whose merge-close unit and one foreign unit are failed.
fn probe() -> FakeProbe {
    let mut probe = FakeProbe::default();
    for (manager, failed) in [
        (
            "--user",
            "pg-merge-close.service loaded failed failed x\nforeign.service loaded failed failed y\n",
        ),
        ("--system", "pganchor.socket loaded failed failed z\n"),
    ] {
        probe.commands.insert(
            format!("systemctl {manager} --failed --plain --no-legend --no-pager"),
            (0, failed.into()),
        );
        probe.commands.insert(
            format!("systemctl {manager} list-units --all --plain --no-legend --no-pager"),
            (0, String::new()),
        );
    }
    let id = "0123456789abcdef0123456789abcdef";
    probe.commands.insert(
        "systemctl --user show pg-merge-close.service --property=InvocationID --value".into(),
        (0, format!("{id}\n")),
    );
    probe.commands.insert(
        "systemctl --system show pganchor.socket --property=InvocationID --value".into(),
        (0, format!("{}\n", "0".repeat(32))),
    );
    probe.commands.insert(
        format!("journalctl --user _SYSTEMD_INVOCATION_ID={id} + INVOCATION_ID={id} + USER_INVOCATION_ID={id} -n 30 --output=json --output-fields=MESSAGE,SYSLOG_IDENTIFIER --no-pager"),
        (0, "{\"MESSAGE\":\"merge-close: keeper request timed out\",\"SYSLOG_IDENTIFIER\":\"plangraph\"}\n{\"MESSAGE\":\"Failed to start.\",\"SYSLOG_IDENTIFIER\":\"systemd\"}\n".into()),
    );
    probe
}

/// Only manifest units alarm, with their own last line, once and then once a day.
#[test]
fn a_failed_manifest_unit_alarms_at_the_start_and_once_a_day() {
    let probe = probe();
    let first = run(&probe, Value::Null, 1000);
    assert!(first.complete, "{:?}", first.blind);
    let summaries: BTreeSet<_> = first.signals.iter().map(|s| s.summary.as_str()).collect();
    assert_eq!(
        summaries,
        BTreeSet::from([
            "pg-merge-close.service failed: merge-close: keeper request timed out",
            "pganchor.socket failed: no invocation recorded",
        ])
    );
    assert!(first.signals[0].remind);
    let later = run(&probe, first.data.clone(), 1000 + 86_399);
    assert!(!later.signals[0].remind);
    assert_eq!(later.data, first.data);
    let next_day = run(&probe, later.data, 1000 + 86_400);
    assert!(next_day.signals[0].remind);
}

/// A cause that could not be read goes out as soon as it is read.
#[test]
fn an_unread_cause_does_not_use_up_the_reminder() {
    let mut unread = probe();
    unread
        .commands
        .retain(|query, _| !query.starts_with("journalctl"));
    let merge_close = |observation: &Observation| {
        let signals = observation.signals.iter();
        signals
            .filter(|signal| signal.summary.starts_with("pg-merge-close"))
            .map(|signal| (signal.summary.clone(), signal.remind))
            .collect::<Vec<_>>()
    };
    let first = run(&unread, Value::Null, 1000);
    let summary = "pg-merge-close.service failed: journal not read";
    assert_eq!(merge_close(&first), [(summary.to_owned(), true)]);
    let second = run(&probe(), first.data, 1300);
    let summary = "pg-merge-close.service failed: merge-close: keeper request timed out";
    assert_eq!(merge_close(&second), [(summary.to_owned(), true)]);
}

/// The alarm reaches every owner the manifest names.
#[test]
fn every_manifest_owner_receives_the_unit_alarm() {
    let manifest = crate::deploy_manifest::Manifest::parse(super::super::MANIFEST).unwrap();
    let config = config::Config::parse(config::BUILTIN).unwrap();
    let check = config.check.iter().find(|check| check.id == ID).unwrap();
    let units = manifest.unit.iter().filter_map(|unit| unit.owner.as_ref());
    let binaries = manifest.binary.iter().filter_map(|bin| bin.owner.as_ref());
    let owners: Vec<_> = units.chain(binaries).collect();
    assert!(!owners.is_empty());
    for owner in owners {
        assert!(check.to.contains(owner), "{owner}");
    }
}
