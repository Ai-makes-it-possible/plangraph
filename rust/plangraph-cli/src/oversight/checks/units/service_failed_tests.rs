use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::inbox::{Reading, Store};
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Run the check on a keeper host.
fn run(probe: &FakeProbe, now: i64) -> Observation {
    let roles = BTreeSet::from(["keeper".to_owned()]);
    let ctx = Context {
        check: &Check::test(ID, 300),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &roles,
        prior: Value::Null,
        now,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

/// Publish one reading into the stored inbox as the runner does; the urgent merge-close lines.
fn sent(store: &Store, probe: &FakeProbe, now: i64) -> Vec<String> {
    let observation = run(probe, now);
    let config = config::Config::parse(config::BUILTIN).unwrap();
    let check = config.check.iter().find(|check| check.id == ID).unwrap();
    let reading = Reading {
        host: "fixture",
        check: ID,
        probe: None,
        dedup: &check.dedup,
        to: &check.to,
        now,
        period: check.period,
        clear_after: check.clear_after,
    };
    let changes = store.edit(|inbox| {
        Ok(inbox.observe_with_coverage(&reading, observation.signals, observation.complete))
    });
    let lines = changes.unwrap().urgent.into_iter();
    let lines = lines.map(|finding| finding.summary);
    lines
        .filter(|line| line.starts_with("pg-merge-close"))
        .collect()
}

const READ: &str = "pg-merge-close.service failed: merge-close: keeper request timed out";
const UNREAD: &str = "pg-merge-close.service failed: cause not read";
const NONE: [&str; 0] = [];
const SHOW: &str = "systemctl --user show pg-merge-close.service --property=InvocationID --value";

/// The same host with a journal that does not answer.
fn unread() -> FakeProbe {
    let mut probe = probe();
    probe
        .commands
        .retain(|query, _| !query.starts_with("journalctl"));
    probe
}

/// The same host once merge-close is no longer failed.
fn recovered() -> FakeProbe {
    let mut probe = probe();
    probe.commands.insert(
        "systemctl --user --failed --plain --no-legend --no-pager".into(),
        (0, String::new()),
    );
    probe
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
    let first = run(&probe, 1000);
    assert!(first.complete, "{:?}", first.blind);
    let summaries: BTreeSet<_> = first.signals.iter().map(|s| s.summary.as_str()).collect();
    assert_eq!(
        summaries,
        BTreeSet::from([READ, "pganchor.socket failed: no invocation recorded"])
    );
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, &probe, 1000), [READ]);
    assert_eq!(sent(&store, &probe, 1000 + 86_399), NONE);
    assert_eq!(sent(&store, &probe, 1000 + 86_400), [READ]);
}

/// A cause that could not be read goes out as soon as it is read.
#[test]
fn an_unread_cause_does_not_use_up_the_reminder() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, &unread(), 1000), [UNREAD]);
    assert_eq!(sent(&store, &unread(), 1300), NONE);
    assert_eq!(sent(&store, &probe(), 1600), [READ]);
    assert_eq!(sent(&store, &probe(), 1900), NONE);
}

/// A journal that stops answering after the cause went out starts no new alert.
#[test]
fn a_delivered_cause_keeps_its_daily_rhythm() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, &probe(), 1000), [READ]);
    assert_eq!(sent(&store, &unread(), 1300), NONE);
    assert_eq!(sent(&store, &unread(), 1000 + 86_400), [UNREAD]);
    assert_eq!(sent(&store, &probe(), 1000 + 86_700), NONE);
}

/// The reminder lasts exactly as long as the finding: a unit that fails again after it closed
/// starts fresh, and its cause goes out as soon as it is read.
#[test]
fn a_reminder_lasts_exactly_as_long_as_its_finding() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, &probe(), 1000), [READ]);
    for now in [1300, 1600] {
        assert_eq!(sent(&store, &recovered(), now), NONE);
    }
    assert_eq!(sent(&store, &probe(), 1900), NONE);
    for now in [2200, 2500, 2800] {
        assert_eq!(sent(&store, &recovered(), now), NONE);
    }
    assert_eq!(sent(&store, &unread(), 3100), [UNREAD]);
    assert_eq!(sent(&store, &probe(), 3400), [READ]);
}

/// The journal read gets what the invocation lookup left of the unit's 8 seconds.
#[test]
fn the_journal_read_gets_what_the_invocation_lookup_left() {
    let mut slow = probe();
    let journal = slow
        .commands
        .keys()
        .find(|query| query.starts_with("journalctl"))
        .unwrap()
        .clone();
    slow.slow.insert(SHOW.into(), Duration::from_secs(3));
    slow.slow.insert(journal.clone(), Duration::from_secs(6));
    let observation = run(&slow, 1000);
    let mut signals = observation.signals.iter();
    assert!(signals.any(|signal| signal.summary == UNREAD));
    let limits = slow.limits.lock().unwrap();
    let limit = |asked: &str| limits.iter().find(|(query, _)| query == asked).unwrap().1;
    assert!(limit(SHOW) > Duration::from_secs(7) && limit(SHOW) <= Duration::from_secs(8));
    assert!(
        limit(&journal) <= Duration::from_secs(5),
        "{:?}",
        limit(&journal)
    );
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
    let observation = run(&slow, 1000);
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
