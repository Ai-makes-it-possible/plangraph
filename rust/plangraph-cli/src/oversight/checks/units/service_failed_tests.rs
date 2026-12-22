use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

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
    let summary = "pg-merge-close.service failed: cause not read";
    assert_eq!(merge_close(&first), [(summary.to_owned(), true)]);
    let second = run(&probe(), first.data, 1300);
    let summary = "pg-merge-close.service failed: merge-close: keeper request timed out";
    assert_eq!(merge_close(&second), [(summary.to_owned(), true)]);
}

/// A journal that stops answering after the cause went out starts no new alert.
#[test]
fn a_delivered_cause_keeps_its_daily_rhythm() {
    let mut unread = probe();
    unread
        .commands
        .retain(|query, _| !query.starts_with("journalctl"));
    let merge_close = |observation: &Observation| {
        let mut signals = observation.signals.iter();
        let signal = signals.find(|signal| signal.summary.starts_with("pg-merge-close"));
        signal.unwrap().remind
    };
    let first = run(&probe(), Value::Null, 1000);
    assert!(merge_close(&first));
    let second = run(&unread, first.data, 1300);
    assert!(!merge_close(&second));
    let next_day = run(&unread, second.data, 1000 + 86_400);
    assert!(merge_close(&next_day));
    let read_again = run(&probe(), next_day.data, 1000 + 86_700);
    assert!(!merge_close(&read_again));
}

/// Slow inventories run beside each other, and a journal that hangs is ended at its own limit
/// without costing another unit's cause: one after another these reads would outlast the runner.
#[test]
fn slow_reads_stay_inside_the_runner_deadline_and_cost_no_other_unit() {
    let mut slow = probe();
    slow.commands.insert(
        "systemctl --user --failed --plain --no-legend --no-pager".into(),
        (0, "pg-merge-close.service loaded failed failed x\npg-oversight.service loaded failed failed y\n".into()),
    );
    slow.commands.insert(
        "systemctl --user show pg-oversight.service --property=InvocationID --value".into(),
        (0, format!("{}\n", "0".repeat(32))),
    );
    for query in [
        "systemctl --user --failed --plain --no-legend --no-pager",
        "systemctl --system --failed --plain --no-legend --no-pager",
        "systemctl --user list-units --all --plain --no-legend --no-pager",
    ] {
        slow.slow.insert(query.into(), Duration::from_secs(6));
    }
    slow.slow.insert(
        "systemctl --user show pg-merge-close.service --property=InvocationID --value".into(),
        Duration::from_secs(60),
    );
    let began = Instant::now();
    let observation = run(&slow, Value::Null, 1000);
    assert!(began.elapsed() < Duration::from_secs(20));
    let summaries: BTreeSet<_> = observation
        .signals
        .iter()
        .map(|signal| signal.summary.as_str())
        .collect();
    assert_eq!(
        summaries,
        BTreeSet::from([
            "pg-merge-close.service failed: cause not read",
            "pg-oversight.service failed: no invocation recorded",
            "pganchor.socket failed: no invocation recorded",
        ])
    );
}

/// The reminder time of a unit lasts as long as its finding: three readings without it.
#[test]
fn a_reminder_is_forgotten_only_when_the_finding_closes() {
    let mut gone = probe();
    gone.commands.insert(
        "systemctl --user --failed --plain --no-legend --no-pager".into(),
        (0, String::new()),
    );
    let remind = |observation: &Observation| {
        let mut signals = observation.signals.iter();
        let signal = signals.find(|signal| signal.summary.starts_with("pg-merge-close"));
        signal.unwrap().remind
    };
    let mut state = run(&probe(), Value::Null, 1000).data;
    for absent in [1, 2] {
        for pass in 0..absent {
            state = run(&gone, state, 1300 + pass).data;
        }
        let back = run(&probe(), state, 1900);
        assert!(!remind(&back), "{absent}");
        state = back.data;
    }
    for pass in 0..3 {
        state = run(&gone, state, 2200 + pass).data;
    }
    assert!(remind(&run(&probe(), state, 3100)));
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
