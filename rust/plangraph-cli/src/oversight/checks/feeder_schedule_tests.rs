use super::super::config::{Config, BUILTIN};
use super::super::finding::Severity;
use super::super::probe_fake::FakeProbe;
use super::{Context, Observation};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

const HOME: &str = "/fixture";
const EVENTS: &str = "/fixture/.local/state/plangraph/feeder/events.jsonl";
const ERROR: &str = include_str!("../../../tests/fixtures/oversight/feeder-error.jsonl");

fn check(id: &str, probe: &FakeProbe, now: i64, prior: Value) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    super::evaluate(&Context {
        check: config.check.iter().find(|row| row.id == id).unwrap(),
        config: &config,
        probe,
        env: &Default::default(),
        home: Path::new(HOME),
        host: "fixture",
        roles: &BTreeSet::from(["worker".into()]),
        prior,
        now,
        heartbeat_age: None,
    })
    .unwrap()
}

/// Oversight raises and clears a notice alarm from persistent counters and timing.
#[test]
fn feeder_notice_alarms_at_twenty_four_hours_only_for_current_streaks() {
    let mut probe = FakeProbe::default();
    let path = format!("{HOME}/.local/state/plangraph/feeder/notices.json");
    let now = 100_000;
    let sample = |since, last_seen| {
        serde_json::json!({
            "fixture": {"quota_stale": {"count":721,"since":since,"last_seen":last_seen}},
            "other-worker": {"windows_ram_live_probe": {"count":4,"since":now-120,"last_seen":now}}
        })
        .to_string()
    };
    probe.file(&path, 7, now, sample(Some(now - 86_399), now));
    assert!(check("feeder.notice", &probe, now, Value::Null)
        .signals
        .is_empty());
    probe.file(&path, 7, now, sample(Some(now - 86_400), now));
    let observed = check("feeder.notice", &probe, now, Value::Null);
    assert_eq!(observed.signals.len(), 1);
    assert_eq!(observed.signals[0].subject, "fixture:quota_stale");
    assert_eq!(observed.signals[0].evidence["count"], 721);
    probe.file(&path, 7, now, sample(None, now));
    assert!(check("feeder.notice", &probe, now, Value::Null)
        .signals
        .is_empty());
    probe.file(&path, 7, now, sample(Some(now - 90_000), now - 1801));
    assert!(check("feeder.notice", &probe, now, Value::Null)
        .signals
        .is_empty());
}

/// A notice streak that began under a computer's former name goes on under its id.
#[test]
fn feeder_notice_streaks_of_a_former_host_name_go_on_under_the_id() {
    let mut probe = FakeProbe::default();
    let path = format!("{HOME}/.local/state/plangraph/feeder/notices.json");
    let now = 100_000;
    let [_, (former, id), ..] = crate::feeder::FORMER_HOST_NAMES;
    let history = serde_json::json!({
        (former): {"quota_stale": {"count":700,"since":now - 86_400,"last_seen":now - 600}},
        (id): {"quota_stale": {"count":3,"since":now - 300,"last_seen":now}}
    });
    probe.file(&path, 7, now, history.to_string());
    let observed = check("feeder.notice", &probe, now, Value::Null);
    assert_eq!(observed.signals.len(), 1, "{:?}", observed.signals);
    assert_eq!(observed.signals[0].subject, format!("{id}:quota_stale"));
    assert_eq!(observed.signals[0].evidence["count"], 703);
}

#[test]
fn feeder_error_requires_the_error_flag_even_for_a_routine_reason() {
    let mut probe = FakeProbe::default();
    let rows =
        r#"{"decision":"refused","reason":"ram","ready":1,"running_writers":1}"#.to_owned() + "\n";
    probe.file(EVENTS, 7, 10_000, rows);
    assert!(check("feeder.error", &probe, 10_000, Value::Null)
        .signals
        .is_empty());
    probe.file(
        EVENTS,
        7,
        10_120,
        r#"{"decision":"refused","reason":"ram","error":true}"#.to_owned() + "\n",
    );
    assert_eq!(
        check("feeder.error", &probe, 10_120, Value::Null).signals[0].severity,
        Severity::Warn
    );
}

#[test]
fn feeder_error_cursor_drains_rotated_file_with_a_torn_row() {
    let mut probe = FakeProbe::default();
    probe.file(EVENTS, 7, 10_000, format!("{ERROR}{}", ERROR.trim_end()));
    let first = check("feeder.error", &probe, 10_000, Value::Null);
    assert_eq!(first.signals[0].severity, Severity::Warn);
    probe.file(format!("{EVENTS}.1"), 7, 10_010, format!("{ERROR}{ERROR}"));
    probe.file(EVENTS, 8, 10_120, "{\"decision\":\"idle\"}\n");
    let second = check("feeder.error", &probe, 10_120, first.data);
    assert_eq!(second.signals[0].severity, Severity::Urgent);
    assert!(check("feeder.error", &probe, 10_240, second.data)
        .signals
        .is_empty());
}

#[test]
fn silent_feeder_fires_after_three_periods() {
    let mut probe = FakeProbe::default();
    probe.commands.insert(
        "systemctl --user is-enabled pg-feeder.timer".into(),
        (0, "enabled\n".into()),
    );
    let first = check("feeder.silent", &probe, 10_000, Value::Null);
    assert!(first.signals.is_empty());
    let before = check("feeder.silent", &probe, 10_359, first.data);
    assert!(before.signals.is_empty());
    assert_eq!(
        check("feeder.silent", &probe, 10_360, before.data).signals[0].severity,
        Severity::Urgent
    );
}

#[test]
fn unowned_old_off_marker_fires() {
    let mut probe = FakeProbe::default();
    probe.file(format!("{HOME}/.config/plangraph/feeder.off"), 2, 100, "");
    let result = check("hold.unowned", &probe, 100 + 21_601, Value::Null);
    assert_eq!(result.signals.len(), 1);
    assert_eq!(result.signals[0].subject, "feeder.off");
}

fn fixture_rows(rows: &[(&str, usize)]) -> String {
    let source = include_str!("../../../tests/fixtures/oversight/feeder-classification.json");
    let fixtures: Value = serde_json::from_str(source).unwrap();
    let mut log = String::new();
    for (name, count) in rows {
        let row = fixtures[*name].as_object().unwrap();
        for _ in 0..*count {
            log.push_str(&serde_json::to_string(row).unwrap());
            log.push('\n');
        }
    }
    log
}

#[test]
fn routine_refusals_do_not_fire() {
    let mut probe = FakeProbe::default();
    probe.file(EVENTS, 7, 10_000, fixture_rows(&[("routine", 32)]));
    for id in ["feeder.error", "feeder.refusal"] {
        let result = check(id, &probe, 10_000, Value::Null);
        assert!(result.complete && result.signals.is_empty(), "{id}");
    }
}

#[test]
fn feeder_stuck_reaches_thirty_only_for_uninterrupted_routine_waiting() {
    let mut probe = FakeProbe::default();
    let first = fixture_rows(&[("routine", 29), ("busy", 1), ("routine", 29)]);
    probe.file(EVENTS, 7, 10_000, &first);
    let initial = check("feeder.stuck", &probe, 10_000, Value::Null);
    assert!(initial.complete && initial.signals.is_empty());

    probe.file(EVENTS, 7, 10_120, first + &fixture_rows(&[("routine", 1)]));
    let next = check("feeder.stuck", &probe, 10_120, initial.data);
    assert_eq!(next.signals.len(), 1);
    assert_eq!(next.signals[0].subject, "ram");
    assert_eq!(next.signals[0].evidence["consecutive"], 30);
}

#[test]
fn feeder_refusal_reads_unknown_reasons_in_mixed_rows() {
    let mut probe = FakeProbe::default();
    probe.file(
        EVENTS,
        7,
        10_000,
        fixture_rows(&[("mixed", 32), ("unknown", 3)]),
    );
    let result = check("feeder.refusal", &probe, 10_000, Value::Null);
    let subjects: BTreeSet<_> = result
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        BTreeSet::from(["keeper request failed", "quota service unavailable"])
    );
    assert!(check("feeder.stuck", &probe, 10_000, Value::Null)
        .signals
        .is_empty());
}

/// Incomplete legacy evidence leaves the existing streak for the next classified refusal.
#[test]
fn legacy_feeder_events_do_not_clear_findings_or_extend_a_streak() {
    let mut probe = FakeProbe::default();
    let log = fixture_rows(&[("routine", 29), ("legacy", 1)]);
    probe.file(EVENTS, 7, 10_000, &log);
    let legacy = check("feeder.stuck", &probe, 10_000, Value::Null);
    assert!(!legacy.complete && legacy.signals.is_empty());
    assert_eq!(legacy.data["reason_streaks"]["ram"], 29);
    probe.file(
        EVENTS,
        7,
        10_120,
        log + &fixture_rows(&[("routine", 1), ("no_count", 1)]),
    );
    let recorded = check("feeder.stuck", &probe, 10_120, legacy.data);
    assert!(!recorded.complete);
    assert_eq!(recorded.signals.len(), 1);
    assert_eq!(recorded.signals[0].subject, "ram");
    assert_eq!(recorded.signals[0].evidence["consecutive"], 30);
    assert_eq!(recorded.data["reason_streaks"]["ram"], 30);
    probe.file(EVENTS, 8, 10_240, fixture_rows(&[("legacy", 4)]));
    let refusal = check("feeder.refusal", &probe, 10_240, Value::Null);
    assert!(!refusal.complete && refusal.signals.is_empty());
}

#[test]
fn feeder_error_takes_precedence_over_all_refusal_fields() {
    let mut probe = FakeProbe::default();
    probe.file(EVENTS, 7, 10_000, fixture_rows(&[("error", 32)]));
    let result = check("feeder.error", &probe, 10_000, Value::Null);
    assert_eq!(result.signals.len(), 1);
    assert_eq!(result.signals[0].severity, Severity::Urgent);
    for id in ["feeder.refusal", "feeder.stuck"] {
        assert!(
            check(id, &probe, 10_000, Value::Null).signals.is_empty(),
            "{id}"
        );
    }
}

/// Incomplete events prevent feeder findings from clearing even before valid rows.
#[test]
fn beta_regression_feeder_batch_coverage() {
    let mut probe = FakeProbe::default();
    probe.file(
        EVENTS,
        7,
        10_000,
        fixture_rows(&[("legacy", 1), ("routine", 1)]),
    );
    for id in ["feeder.refusal", "feeder.stuck"] {
        assert!(!check(id, &probe, 10_000, Value::Null).complete, "{id}");
    }
}

/// Metrics and detail text can vary while the same refusal persists.
#[test]
fn beta_regression_feeder_reason_streaks() {
    let mut probe = FakeProbe::default();
    for (id, count, cases) in [
        ("feeder.stuck", 30, vec![("cpu_pressure", " avg300=")]),
        (
            "feeder.refusal",
            3,
            vec![("barren_rate", ":"), ("quota_stale", ": detail ")],
        ),
    ] {
        let rows: String = (0..count)
            .map(|index| {
                let reasons: Vec<_> = cases
                    .iter()
                    .map(|(code, separator)| format!("{code}{separator}{index}"))
                    .collect();
                let routine = if id == "feeder.stuck" {
                    reasons.as_slice()
                } else {
                    &[]
                };
                serde_json::json!({
                    "decision": "refused", "eligible_item_count": 1, "running_writer_count": 0,
                    "refusals": reasons, "routine_reasons": routine,
                })
                .to_string()
                    + "\n"
            })
            .collect();
        probe.file(EVENTS, 7, 10_000, rows);
        let result = check(id, &probe, 10_000, Value::Null);
        assert_eq!(result.signals.len(), cases.len(), "{id}");
        for signal in result.signals {
            assert_eq!(signal.evidence["consecutive"], count);
            assert!(cases.iter().any(|(code, _)| signal.subject == *code));
        }
    }
}

/// Re-enabling the timer gives it a fresh observation window.
#[test]
fn beta_regression_feeder_silence_after_reenable() {
    let mut probe = FakeProbe::default();
    let timer = "systemctl --user is-enabled pg-feeder.timer".to_owned();
    probe.commands.insert(timer.clone(), (0, "disabled".into()));
    probe.file(
        EVENTS,
        7,
        1,
        "{\"decision\":\"idle\",\"at\":\"1970-01-01T00:00:01Z\"}\n",
    );
    let disabled = check("feeder.silent", &probe, 9_999, Value::Null);
    probe.commands.insert(timer, (0, "enabled".into()));
    let restarted = check("feeder.silent", &probe, 10_000, disabled.data);
    assert!(restarted.signals.is_empty());
    assert_eq!(
        check("feeder.silent", &probe, 10_360, restarted.data)
            .signals
            .len(),
        1
    );
}

/// A hold loses ownership at the declared deadline even within its age limit.
#[test]
fn beta_regression_feeder_expired_owner() {
    let mut probe = FakeProbe::default();
    let marker = format!("{HOME}/.config/plangraph/feeder.off");
    probe.file(&marker, 2, 100, "");
    probe.file(
        format!("{marker}.owner"),
        3,
        100,
        "owner = 'fixture'\nlift = 'after review'\ndeadline = '1970-01-01T00:03:20Z'\n",
    );
    assert!(check("hold.unowned", &probe, 199, Value::Null)
        .signals
        .is_empty());
    assert_eq!(
        check("hold.unowned", &probe, 200, Value::Null)
            .signals
            .len(),
        1
    );
}

/// A recorded tick with a noticed source gap is a coverage gap, not an evaluation.
#[test]
fn feeder_shadow_reports_a_noticed_source_gap_as_a_failed_tick() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shadow.json");
    let now = 100_000;
    for (host, kind) in [
        ("fixture-a", "quota_stale"),
        ("fixture-b", "windows_ram_live_probe"),
    ] {
        let row = serde_json::json!({"host":host,"decision":"would_spawn","notice_kinds":[kind]});
        crate::feeder::shadow::record(&path, now, &row).unwrap();
    }
    let mut probe = FakeProbe::default();
    probe.file(
        format!("{HOME}/.local/state/plangraph/feeder/shadow.json"),
        7,
        now,
        std::fs::read_to_string(path).unwrap(),
    );
    let observed = check("feeder.shadow", &probe, now, Value::Null);
    assert_eq!(observed.data["evaluated"], 0);
    assert_eq!(
        observed.data["failed_ticks"].as_array().map(Vec::len),
        Some(2)
    );
    assert!(!observed.complete);
}

/// Only an unbroken run of failed ticks over 15 minutes counts, and only once.
#[test]
fn feeder_ticks_that_all_fail_for_fifteen_minutes_are_one_finding() {
    let shadow = |ticks: &[(i64, bool)]| {
        let rows = ticks.iter().map(|&(at, error)| {
            serde_json::json!({"at":at, "host":"fixture", "batches":[], "idle_slots":0,
                "reason":"source down", "refusals":[], "error":error})
        });
        Value::Array(rows.collect()).to_string()
    };
    let path = format!("{HOME}/.local/state/plangraph/feeder/shadow.json");
    for (ticks, now, found) in [
        (&[(9_100, true), (10_000, true)][..], 10_000, 1),
        (&[(9_101, true), (10_000, true)], 10_000, 0),
        (
            &[(8_000, true), (9_000, false), (9_500, true), (10_000, true)],
            10_000,
            0,
        ),
        (&[(9_000, true), (10_000, true)], 10_601, 0),
    ] {
        let mut probe = FakeProbe::default();
        probe.file(&path, 7, now, shadow(ticks));
        let observed = check("feeder.error", &probe, now, Value::Null);
        assert_eq!(observed.signals.len(), found, "{ticks:?} at {now}");
    }
    let mut probe = FakeProbe::default();
    probe.file(&path, 7, 10_000, shadow(&[(9_000, true), (10_000, true)]));
    probe.file(EVENTS, 8, 10_000, ERROR);
    let live = check("feeder.error", &probe, 10_000, Value::Null);
    assert_eq!(live.signals.len(), 1, "{:?}", live.signals);
    assert_ne!(live.signals[0].subject, "every-tick-failed");
}

/// A live error streak that ended long ago does not hide repeated refusals that leave only
/// shadow rows; one whose newest event lies in the window still does.
#[test]
fn an_old_live_error_streak_does_not_hide_failing_shadow_ticks() {
    let path = format!("{HOME}/.local/state/plangraph/feeder/shadow.json");
    let rows = [9_000, 9_500, 10_000].map(|at| {
        serde_json::json!({"at":at, "host":"fixture", "batches":[], "idle_slots":0,
            "reason":"settings refused", "refusals":[], "error":true})
    });
    for (last_event, found) in [(1_000, 1), (9_900, 0)] {
        let mut probe = FakeProbe::default();
        probe.file(&path, 7, 10_000, Value::Array(rows.to_vec()).to_string());
        let prior = serde_json::json!({"offset":0,"streak":1000,"last_event":last_event});
        let observed = check("feeder.error", &probe, 10_000, prior);
        assert_eq!(
            observed.signals.len(),
            found,
            "{last_event}: {:?}",
            observed.signals
        );
        if found == 1 {
            assert_eq!(observed.signals[0].subject, "every-tick-failed");
        }
    }
}
