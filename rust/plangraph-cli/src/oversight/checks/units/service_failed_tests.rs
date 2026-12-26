use super::*;
use crate::oversight::clock::FakeClock;
use crate::oversight::config::{self, Check};
use crate::oversight::inbox::Store;
use crate::oversight::outbox::deliver;
use crate::oversight::probe_fake::FakeProbe;
use crate::oversight::runner::{run_checks, RunReport, Runtime};
use std::collections::BTreeSet;
use std::sync::Arc;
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

/// One run of the check up to the point where its urgent lines go out.
fn checked(store: &Store, probe: FakeProbe, now: i64) -> Result<RunReport, String> {
    let runtime = Runtime {
        env: Default::default(),
        home: "/fixture".into(),
        host: "fixture".into(),
        roles: BTreeSet::from(["keeper".to_owned()]),
        config: config::Config::parse(config::BUILTIN).unwrap(),
        probe: Arc::new(probe),
    };
    let limit = Duration::from_secs(30);
    run_checks(&FakeClock(now), Arc::new(runtime), store, Some(ID), limit)
}

/// A whole run as the command makes it; the merge-close lines given to a bus that answers so.
fn given(store: &Store, probe: FakeProbe, now: i64, answer: Result<(), String>) -> Vec<String> {
    let report = checked(store, probe, now).unwrap();
    let mut lines = Vec::new();
    let mut send = |_: &str, message: &str| {
        let detail = message
            .split_once(" | ")
            .map_or(message, |(detail, _)| detail);
        let summary = detail.splitn(4, ' ').nth(3).unwrap();
        if summary.contains("pg-merge-close") {
            lines.push(summary.to_owned());
        }
        answer.clone()
    };
    // One line in each delivery: these cases follow each cause, not how lines share a message.
    for line in &report.urgent {
        let one = std::slice::from_ref(line);
        assert!(deliver(store, one, now, &mut send, &mut |_| ()).is_empty());
    }
    lines
}

/// The merge-close lines of a run whose notifications go through.
fn sent(store: &Store, probe: FakeProbe, now: i64) -> Vec<String> {
    given(store, probe, now, Ok(()))
}

const READ: &str = "pg-merge-close.service failed: result exit-code, exit status 1";
const UNREAD: &str = "pg-merge-close.service failed: cause not read";
const NONE: [&str; 0] = [];
const SHOW: &str =
    "systemctl --user show pg-merge-close.service --property=Result --property=ExecMainCode --property=ExecMainStatus --property=InvocationID";

/// The same host with a manager that does not answer for the unit.
fn unread() -> FakeProbe {
    let mut probe = probe();
    probe.commands.remove(SHOW);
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
    let invocation = format!("{:032x}", 1);
    probe.commands.insert(
        SHOW.into(),
        (
            0,
            format!("Result=exit-code\nExecMainStatus=1\nInvocationID={invocation}\n"),
        ),
    );
    probe.commands.insert(
        format!("journalctl --user --no-pager --quiet --output=json --all --output-fields=MESSAGE,PRIORITY --lines=64 _SYSTEMD_INVOCATION_ID={invocation} _SYSTEMD_USER_UNIT=pg-merge-close.service"),
        (0, String::new()),
    );
    probe.commands.insert(
        "systemctl --system show pganchor.socket --property=Result --property=ExecMainCode --property=ExecMainStatus --property=InvocationID"
            .into(),
        (0, "Result=trigger-limit-hit\nInvocationID=\n".into()),
    );
    probe
}

/// Only manifest units alarm, with their result, once and then once a day.
#[test]
fn a_failed_manifest_unit_alarms_at_the_start_and_once_a_day() {
    let probe = probe();
    let first = run(&probe, 1000);
    assert!(first.complete, "{:?}", first.blind);
    let summaries: BTreeSet<_> = first.signals.iter().map(|s| s.summary.as_str()).collect();
    assert_eq!(
        summaries,
        BTreeSet::from([READ, "pganchor.socket failed: result trigger-limit-hit"])
    );
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, self::probe(), 1000), [READ]);
    assert_eq!(sent(&store, self::probe(), 1000 + 86_399), NONE);
    assert_eq!(sent(&store, self::probe(), 1000 + 86_400), [READ]);
}

/// The number of a killed process is its signal, not an exit status.
#[test]
fn a_killed_unit_is_named_by_its_signal() {
    let mut probe = probe();
    probe.commands.insert(
        SHOW.into(),
        (
            0,
            "Result=signal\nExecMainCode=2\nExecMainStatus=9\n".into(),
        ),
    );
    let seen = run(&probe, 1000);
    let killed = "pg-merge-close.service failed: result signal, signal 9; journal not read";
    assert!(seen.signals.iter().any(|signal| signal.summary == killed));
}

/// A cause that could not be read goes out as soon as it is read.
#[test]
fn an_unread_cause_does_not_use_up_the_reminder() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, unread(), 1000), [UNREAD]);
    assert_eq!(sent(&store, unread(), 1300), NONE);
    assert_eq!(sent(&store, probe(), 1600), [READ]);
    assert_eq!(sent(&store, probe(), 1900), NONE);
}

/// A manager that stops answering after the cause went out starts no new alert.
#[test]
fn a_delivered_cause_keeps_its_daily_rhythm() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, probe(), 1000), [READ]);
    assert_eq!(sent(&store, unread(), 1300), NONE);
    assert_eq!(sent(&store, unread(), 1000 + 86_400), [UNREAD]);
    assert_eq!(sent(&store, probe(), 1000 + 86_700), NONE);
}

/// The reminder lasts exactly as long as the finding: a unit that fails again after it closed
/// starts fresh, and its cause goes out as soon as it is read.
#[test]
fn a_reminder_lasts_exactly_as_long_as_its_finding() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, probe(), 1000), [READ]);
    for now in [1300, 1600] {
        assert_eq!(sent(&store, recovered(), now), NONE);
    }
    assert_eq!(sent(&store, probe(), 1900), NONE);
    for now in [2200, 2500, 2800] {
        assert_eq!(sent(&store, recovered(), now), NONE);
    }
    assert_eq!(sent(&store, unread(), 3100), [UNREAD]);
    assert_eq!(sent(&store, probe(), 3400), [READ]);
}

/// A line the bus did not take is still due, at the start and for the daily reminder.
#[test]
fn a_failed_notification_leaves_the_reminder_due() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let down = || Err("bus unavailable".to_owned());
    assert_eq!(given(&store, probe(), 1000, down()), [READ]);
    assert_eq!(sent(&store, probe(), 1300), [READ]);
    assert_eq!(sent(&store, probe(), 1600), NONE);
    assert_eq!(given(&store, probe(), 1300 + 86_400, down()), [READ]);
    assert_eq!(sent(&store, probe(), 1600 + 86_400), [READ]);
    assert_eq!(sent(&store, probe(), 1900 + 86_400), NONE);
}

/// A run that cannot write its checkpoint after the inbox never sends; the next one does.
#[test]
fn a_failed_checkpoint_write_leaves_the_reminder_due() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let checkpoint = state.path().join("state").join(format!("{ID}.json"));
    let mut blocked = probe();
    blocked.obstruct = Some(checkpoint.clone());
    assert!(checked(&store, blocked, 1000).is_err());
    std::fs::remove_dir(checkpoint).unwrap();
    let inbox = store.read().unwrap();
    assert!(!inbox.list("overseer", 1000).is_empty());
    assert_eq!(sent(&store, probe(), 1300), [READ]);
    assert_eq!(sent(&store, probe(), 1600), NONE);
}

/// A run killed before it could notify does not use up the first readable cause.
#[test]
fn a_cause_read_by_a_killed_run_still_goes_out() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    assert_eq!(sent(&store, unread(), 1000), [UNREAD]);
    checked(&store, probe(), 1300).unwrap();
    assert_eq!(sent(&store, probe(), 1600), [READ]);
    assert_eq!(sent(&store, probe(), 1900), NONE);
}

/// Two runs overlap and record their lines in the wrong order: the older receipt of the partial
/// line does not replace the newer one of the full line, also within one second.
#[test]
fn an_older_receipt_does_not_replace_a_newer_one() {
    for newer_at in [1300, 1000] {
        let state = tempfile::tempdir().unwrap();
        let store = Store::new(state.path());
        let older = checked(&store, unread(), 1000).unwrap();
        let newer = checked(&store, probe(), newer_at).unwrap();
        for report in [newer, older] {
            assert!(deliver(&store, &report.urgent, 1300, |_, _| Ok(()), &mut |_| ()).is_empty());
        }
        assert_eq!(sent(&store, probe(), 1600), NONE, "{newer_at}");
    }
}

/// Whether the stored merge-close finding has closed.
fn closed(store: &Store) -> bool {
    let inbox = store.read().unwrap();
    let mut rows = inbox.list("overseer", 100_000).into_iter();
    let row = rows.find(|row| row.summary.contains("pg-merge-close"));
    !row.unwrap().is_open()
}

/// A run killed before the send: the alert still goes out although the unit has recovered, says
/// so, goes out once, and the finding closes after that.
#[test]
fn an_alert_without_a_receipt_outlives_the_recovery() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    checked(&store, probe(), 1000).unwrap();
    let late = format!("recovered: {READ}");
    assert_eq!(sent(&store, recovered(), 1300), [late]);
    assert_eq!(sent(&store, recovered(), 1600), NONE);
    assert_eq!(sent(&store, recovered(), 1900), NONE);
    assert!(closed(&store));
}

/// Healthy samples hold a finding without a receipt for a day at most.
#[test]
fn a_recovered_alert_is_held_for_a_day_at_most() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    checked(&store, probe(), 1000).unwrap();
    let down = || Err("bus unavailable".to_owned());
    for now in [1300, 1600, 1900, 2200] {
        given(&store, recovered(), now, down());
        assert!(!closed(&store), "{now}");
    }
    given(&store, recovered(), 1000 + 86_400, down());
    assert!(closed(&store));
}

/// The first healthy sample may come a day late: the line still says that the unit recovered.
#[test]
fn a_late_healthy_sample_still_says_recovered() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    checked(&store, probe(), 1000).unwrap();
    let late = format!("recovered: {READ}");
    assert_eq!(sent(&store, recovered(), 1000 + 86_400), [late]);
}

/// The receipt of a partial line that arrives after a fuller one was read leaves that one due.
#[test]
fn an_older_partial_receipt_leaves_the_full_line_due() {
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let older = checked(&store, unread(), 1000).unwrap();
    // This run is killed before its send.
    checked(&store, probe(), 1300).unwrap();
    assert!(deliver(&store, &older.urgent, 1300, |_, _| Ok(()), &mut |_| ()).is_empty());
    let late = format!("recovered: {READ}");
    assert_eq!(sent(&store, recovered(), 1600), [late]);
}

/// Slow inventories run beside each other, and a unit read that hangs is ended at its own limit
/// without costing another unit's cause: one after another these reads would outlast the runner.
#[test]
fn slow_reads_stay_inside_the_runner_deadline_and_cost_no_other_unit() {
    let mut slow = probe();
    slow.commands.insert(
        "systemctl --user --failed --plain --no-legend --no-pager".into(),
        (0, "pg-merge-close.service loaded failed failed x\npg-oversight.service loaded failed failed y\n".into()),
    );
    slow.commands.insert(
        "systemctl --user show pg-oversight.service --property=Result --property=ExecMainCode --property=ExecMainStatus --property=InvocationID"
            .into(),
        (0, "Result=timeout\nExecMainStatus=0\n".into()),
    );
    for query in [
        "systemctl --user --failed --plain --no-legend --no-pager",
        "systemctl --system --failed --plain --no-legend --no-pager",
        "systemctl --user list-units --all --plain --no-legend --no-pager",
    ] {
        slow.slow.insert(query.into(), Duration::from_secs(6));
    }
    slow.slow.insert(SHOW.into(), Duration::from_secs(60));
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
            "pg-oversight.service failed: result timeout; journal not read",
            "pganchor.socket failed: result trigger-limit-hit",
        ])
    );
}

/// Every declared manifest owner is covered by the unit check's overseer destination.
#[test]
fn unit_alarms_address_the_site_overseer_for_owned_units() {
    let manifest = crate::deploy_manifest::Manifest::parse(super::super::MANIFEST).unwrap();
    let config = config::Config::parse(config::BUILTIN).unwrap();
    let check = config.check.iter().find(|check| check.id == ID).unwrap();
    assert!(manifest.unit.iter().any(|unit| unit.owner.is_some()));
    assert!(manifest.binary.iter().any(|binary| binary.owner.is_some()));
    assert_eq!(check.to, ["overseer"]);
    let unit_owners = manifest.unit.iter().filter_map(|unit| unit.owner.as_ref());
    let binary_owners = manifest.binary.iter().filter_map(|bin| bin.owner.as_ref());
    for owner in unit_owners.chain(binary_owners) {
        assert!(
            check.to.contains(owner),
            "manifest owner {owner} has no unit alarm route"
        );
    }
}
