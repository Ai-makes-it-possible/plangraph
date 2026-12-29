use super::super::{config::Check, probe_fake::FakeProbe};
use super::units::*;
use crate::deploy_manifest::Scope;
use crate::oversight::finding::Severity;

fn monitored(name: &str, period: Option<i64>) -> Unit {
    Unit {
        name: name.into(),
        period,
        scope: Scope::User,
        expected: true,
    }
}

#[test]
fn failed_result_fires() {
    let check = Check::test("timer.failed", 300);
    let unit = monitored("fixture.service", None);
    let properties =
        properties("Result=exit-code\nExecMainStatus=2\nActiveState=failed\n").unwrap();
    let signals = failed(
        &check,
        "fixture",
        &unit,
        &properties,
        &mut Default::default(),
    )
    .unwrap();
    assert_eq!(signals[0].severity, Severity::Warn);
    assert_eq!(signals[0].subject, "fixture.service");
}

#[test]
fn late_timer_fires() {
    let mut check = Check::test("timer.late", 300);
    check.limit = 3;
    let unit = monitored("fixture.timer", Some(120));
    let properties = properties("UnitFileState=enabled\nLastTriggerUSec=1000\n").unwrap();
    assert!(late(&check, "fixture", &unit, &properties, 1359)
        .unwrap()
        .is_empty());
    assert_eq!(
        late(&check, "fixture", &unit, &properties, 1361).unwrap()[0].severity,
        Severity::Warn
    );
}

#[test]
fn exit_0_with_repeating_warning_fires() {
    let unit = monitored("fixture.service", None);
    let mut probe = FakeProbe::default();
    let rows = (0..10)
        .map(|i| {
            serde_json::json!({"MESSAGE": format!("keeper returned invalid JSON at attempt {i}")})
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    probe.commands.insert(
        "journalctl --user -u fixture.service --since -60min -p warning --output=json --output-fields=MESSAGE --no-pager"
            .into(),
        (0, rows),
    );
    let snapshot = properties("Result=success\nExecMainStatus=0\nActiveState=inactive\n").unwrap();
    let signals = noisy(&probe, &unit, &snapshot, 10).unwrap();
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].evidence["count"], 10);
    // The warning is the unit's own line: the finding counts it and never repeats it.
    let published = format!("{signals:?}");
    assert!(!published.contains("invalid JSON"), "{published}");
}

/// Read `messages` as the last hour of the Keeper's journal, every line at info priority.
fn keeper_findings(messages: &[String]) -> Vec<crate::oversight::finding::Signal> {
    let unit = monitored("plangraph-keeper.service", None);
    let mut probe = FakeProbe::default();
    let rows = std::iter::once(("systemd", "Failed to set up the unit"))
        .chain(
            messages
                .iter()
                .map(|message| ("plangraph", message.as_str())),
        )
        .map(|(from, message)| {
            serde_json::json!({"MESSAGE": message, "SYSLOG_IDENTIFIER": from}).to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    probe.commands.insert(
        "journalctl --user -u plangraph-keeper.service --since -60min --output=json --output-fields=MESSAGE,SYSLOG_IDENTIFIER --no-pager"
            .into(),
        (0, rows),
    );
    let snapshot = properties("Result=success\nExecMainStatus=0\nActiveState=active\n").unwrap();
    noisy(&probe, &unit, &snapshot, 10).unwrap()
}

#[test]
fn one_keeper_error_line_and_one_traceback_give_two_findings() {
    let lines = [
        "Fleet snapshot projection failed",
        "----------------------------------------",
        "Exception occurred during processing of request from ('127.0.0.1', 9)",
        "Traceback (most recent call last):",
        "  File \"server.py\", line 3, in handle",
        "    raise KeyError(name)",
        "KeyError: 'name'",
        "----------------------------------------",
    ]
    .map(String::from);
    let signals = keeper_findings(&lines);
    let texts: Vec<_> = signals
        .iter()
        .map(|signal| signal.evidence["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "Fleet snapshot projection failed",
            "Traceback: KeyError: 'name'"
        ]
    );
    assert!(signals.iter().all(|signal| signal.evidence["count"] == 1));
}

#[test]
fn ten_thousand_timing_lines_of_the_keeper_give_no_finding() {
    let kinds = [
        "keeper: request_timing kind=read wait_ms=1 verb=ready",
        "keeper: lock_wait phase=snapshot holder=none",
        "keeper: lock_hold holder=write hold_ms=4",
        "keeper: snapshot_build mode=automatic outcome=ok elapsed_ms=9",
        "keeper: reaper_timing kind=other wait_ms=2",
        "keeper: client_hangup count=3",
        "keeper: merge_index_refresh repos=3 failed=0 seconds=1.0 generation=4 outcome=ready",
        "keeper: snapshot build recovered after 2 failed attempts",
        "keeper: merge_close_named {\"outcome\":\"scanned\",\"dispositions\":[\"refused\"]}",
        "{\"elapsed_ms\":4,\"event\":\"merge_refresh_release_snapshot\",\"hosts\":2,\"unavailable\":0}",
    ];
    let lines: Vec<_> = (0..10_000)
        .map(|n| kinds[n % kinds.len()].to_owned())
        .collect();
    assert!(keeper_findings(&lines).is_empty());
}

#[test]
fn a_failure_the_keeper_names_is_counted_once_per_line() {
    let lines: Vec<_> = (0..3)
        .map(|n| format!("keeper: request failed: ConnectionLost attempt {n}"))
        .collect();
    let signals = keeper_findings(&lines);
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].evidence["count"], 3);
}

#[test]
fn every_way_the_keeper_words_a_failure_gives_a_finding() {
    let lines = [
        "keeper: fatal: postgres connection lost",
        "keeper: REFUSED by the anchor log: chain broken",
        "keeper: anchor not written: socket closed",
        "keeper: host_sync_release_receipts_unavailable: no registry",
        "keeper: merge_index_refresh repos=3 failed=1 seconds=1.0 generation=4 outcome=ready",
        "keeper: snapshot build failed (OSError), 1 consecutive; stale, retrying",
    ]
    .map(String::from);
    assert_eq!(keeper_findings(&lines).len(), lines.len());
}

#[test]
fn a_chained_traceback_gives_one_finding() {
    let lines = [
        "Traceback (most recent call last):",
        "  File \"store.py\", line 3, in read",
        "KeyError: 'row'",
        "",
        "During handling of the above exception, another exception occurred:",
        "",
        "Traceback (most recent call last):",
        "  File \"api.py\", line 9, in answer",
        "RuntimeError: cannot answer",
        "",
        "The above exception was the direct cause of the following exception:",
        "",
        "Traceback (most recent call last):",
        "  File \"api.py\", line 12, in handle",
        "ValueError: no reply",
    ]
    .map(String::from);
    let signals = keeper_findings(&lines);
    assert_eq!(signals.len(), 1, "{signals:?}");
    assert_eq!(signals[0].evidence["text"], "Traceback: KeyError: 'row'");
}

#[test]
fn baseline_unit_is_silent_until_new_one() {
    let accepted = std::collections::BTreeSet::from(["user/fixture.service".into()]);
    let mut current = accepted.clone();
    assert!(new_failed("fixture", &current, &accepted).is_empty());
    current.insert("system/new.service".into());
    let signals = new_failed("fixture", &current, &accepted);
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].subject, "system/new.service");
}

/// Every deployed timer has a period, including dynamically installed templates.
#[test]
fn every_deployed_timer_has_an_oversight_period() {
    use crate::oversight::config::{Config, BUILTIN};
    let config = Config::parse(BUILTIN).unwrap();
    let periods = config.timer_periods();
    let manifest = crate::deploy_manifest::Manifest::parse(super::units::MANIFEST).unwrap();
    let missing: Vec<_> = manifest
        .unit
        .iter()
        .filter(|family| family.not_deployed.is_none())
        .flat_map(|family| {
            family
                .installer
                .as_ref()
                .map_or(&family.files, |installer| &installer.renders)
        })
        .filter(|name| name.ends_with(".timer") && !periods.contains_key(name.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "missing configured periods: {missing:?}"
    );
}

/// A lost unit observation retains counters and still publishes known peer failures.
#[test]
fn unit_failure_preserves_other_units() {
    use crate::oversight::{checks::Context, config};
    use serde_json::json;
    let mut probe = FakeProbe::default();
    let units = [
        monitored("known.service", None),
        monitored("unreadable.service", None),
    ];
    probe.commands.insert(
        "systemctl --user show known.service --property=Result,ExecMainStatus,ActiveState,LastTriggerUSec,UnitFileState,LoadState".into(),
        (0, "Result=exit-code\nActiveState=failed\n".into()),
    );
    let ctx = Context {
        check: &Check::test("timer.failed", 60),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe: &probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: json!({"user/known.service":2,"user/unreadable.service":1}),
        now: 100,
        heartbeat_age: None,
    };
    let observation = evaluate_units(&ctx, &units, Vec::new()).unwrap();
    assert!(!observation.complete);
    assert!(observation.blind.unwrap().contains("unreadable.service"));
    assert_eq!(observation.signals[0].evidence["consecutive"], 3);
    assert_eq!(observation.data["user/unreadable.service"], 1);
}

/// A timer that is off says which marker or hold keeps it off, or that none is recorded.
#[test]
fn a_timer_that_is_off_names_its_marker_or_hold() {
    use crate::oversight::{checks::Context, config};
    let timer = "pg-merge-close.timer";
    let home = std::path::Path::new("/fixture");
    let record = crate::host_sync::release::hold_record(home, timer);
    let marker = home.join(".config/plangraph/merge-close.off");
    let off = "UnitFileState=disabled\nActiveState=inactive\nLastTriggerUSec=\n";
    let late = "UnitFileState=enabled\nActiveState=active\nLastTriggerUSec=1000\n";
    let masked = "UnitFileState=masked\nActiveState=inactive\nLastTriggerUSec=\n";
    for (snapshot, file, expected) in [
        (off, None, Some("no reason is recorded")),
        (
            off,
            Some(&marker),
            Some("the marker merge-close.off holds it"),
        ),
        (off, Some(&record), Some("a host-sync hold record holds it")),
        (masked, Some(&record), Some("it is masked")),
        (late, Some(&marker), None),
    ] {
        let mut probe = FakeProbe::default();
        probe.commands.insert(
            format!("systemctl --user show {timer} --property=Result,ExecMainStatus,ActiveState,LastTriggerUSec,UnitFileState,LoadState"),
            (0, snapshot.into()),
        );
        if let Some(file) = file {
            probe.file(file, 1, 1, "");
        }
        let ctx = Context {
            check: &Check::test("timer.late", 300),
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe: &probe,
            env: &Default::default(),
            home,
            host: "fixture",
            roles: &Default::default(),
            prior: serde_json::Value::Null,
            now: 100_000,
            heartbeat_age: None,
        };
        let observed = evaluate_units(&ctx, &[monitored(timer, Some(120))], Vec::new()).unwrap();
        let signal = &observed.signals[0];
        assert_eq!(signal.evidence["reason"].as_str(), expected, "{snapshot}");
        if let Some(expected) = expected {
            assert!(signal.summary.ends_with(expected), "{}", signal.summary);
        }
    }
}

/// Prefer the snapshot's current observation, retaining the journal fallback when it is unreadable.
#[test]
fn a_projection_journal_record_backs_up_an_unreadable_snapshot() {
    use crate::oversight::{checks::Context, config};
    use serde_json::{json, Value};
    let home = std::path::Path::new("/fixture");
    let path = home.join(".local/share/plangraph/plan.snapshot.json");
    let unit = monitored("plangraph-keeper.service", None);
    let mut probe = FakeProbe::default();
    probe.commands.insert(
        "systemctl --user show plangraph-keeper.service --property=Result,ExecMainStatus,ActiveState,LastTriggerUSec,UnitFileState,LoadState".into(),
        (0, "Result=success\nExecMainStatus=0\nActiveState=active\n".into()),
    );
    let rows = [
        "WARNING:plangraph.keeper.snapshot_io:Fleet snapshot projection failed: RuntimeError: projection unavailable",
        "keeper: snapshot build failed (OSError), 1 consecutive; stale, retrying",
    ].map(|message| json!({"MESSAGE":message,"SYSLOG_IDENTIFIER":"keeper",
        "__REALTIME_TIMESTAMP":"1767225600500000"}).to_string());
    probe.commands.insert(
        "journalctl --user -u plangraph-keeper.service --since -60min --output=json --output-fields=MESSAGE,SYSLOG_IDENTIFIER --no-pager".into(),
        (0, rows.join("\n")),
    );
    for (body, count) in [
        ("{", 2),
        (
            r#"{"generated":"2026-01-01T00:00:00Z","items":[],"fleet_error":"projection_failed"}"#,
            1,
        ),
        (r#"{"generated":"2026-01-01T00:00:00Z","items":[]}"#, 2),
        (r#"{"generated":"2026-01-01T00:00:01Z","items":[]}"#, 1),
    ] {
        probe.file(&path, 1, 100, body);
        let ctx = Context {
            check: &Check::test("timer.noisy", 60),
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe: &probe,
            env: &Default::default(),
            home,
            host: "fixture",
            roles: &["keeper".into()].into_iter().collect(),
            prior: Value::Null,
            now: 100,
            heartbeat_age: None,
        };
        let observation = evaluate_units(&ctx, std::slice::from_ref(&unit), Vec::new()).unwrap();
        assert_eq!(
            observation.signals.len(),
            count,
            "{body}: {:?}",
            observation.signals
        );
        assert!(observation
            .signals
            .iter()
            .any(|row| row.summary.contains("snapshot build failed")));
    }
}
