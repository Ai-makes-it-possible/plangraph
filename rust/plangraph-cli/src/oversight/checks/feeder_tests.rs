use super::super::config::{Config, BUILTIN};
use super::super::finding::Severity;
use super::super::probe_fake::FakeProbe;
use super::{Context, Observation};
use serde_json::Value;
use std::path::Path;

const HOME: &str = "/fixture";
const EVENTS: &str = "/fixture/.local/state/plangraph/feeder/events.jsonl";
const ERROR: &str = include_str!("../../../tests/fixtures/oversight/feeder-error.jsonl");

fn check(id: &str, probe: &FakeProbe, now: i64, prior: Value) -> Observation {
    check_with_env(id, probe, now, prior, &Default::default())
}

/// Evaluate the configured check with a fixture environment.
fn check_with_env(
    id: &str,
    probe: &FakeProbe,
    now: i64,
    prior: Value,
    env: &std::collections::BTreeMap<String, String>,
) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    super::evaluate(&Context {
        check: config.check.iter().find(|row| row.id == id).unwrap(),
        config: &config,
        probe,
        env,
        host: "fixture",
        roles: &Default::default(),
        home: Path::new(HOME),
        prior,
        now,
        heartbeat_age: None,
    })
    .unwrap()
}

/// Incomplete refusal evidence leaves an approaching alarm's streak intact.
#[test]
fn feeder_streak_survives_an_incomplete_refusal() {
    let mut probe = FakeProbe::default();
    let routine = r#"{"decision":"refused","reason":"ram","capacity":{"running_writers":0}}"#;
    let legacy = r#"{"decision":"refused","reason":"ram"}"#;
    let mut events = format!("{}{}\n", format!("{routine}\n").repeat(29), legacy);
    probe.file(EVENTS, 1, 100, &events);
    let result = check("feeder.stuck", &probe, 100, Value::Null);
    assert!(!result.complete);
    assert!(result.signals.is_empty());
    events.push_str(&format!("{routine}\n"));
    probe.file(EVENTS, 1, 101, &events);
    let result = check("feeder.stuck", &probe, 101, result.data);
    assert_eq!(result.signals[0].evidence["consecutive"], 30);
}

/// The quota hold marker follows the configured spawner state directory.
#[test]
fn quota_hold_uses_the_spawner_state_root() {
    let state_base = Path::new(HOME).join("custom-state");
    for (setting, child) in [
        ("PLANGRAPH_SPAWN_STATE", ""),
        ("XDG_STATE_HOME", "plangraph"),
    ] {
        let mut probe = FakeProbe::default();
        probe.file(state_base.join(child).join("quota-pause"), 1, 10, "");
        let env = [
            (setting.into(), state_base.display().to_string()),
            ("PLANGRAPH_STATE_DIR".into(), "/fixture/legacy-state".into()),
        ]
        .into();
        let result = check_with_env("hold.unowned", &probe, 100, Value::Null, &env);
        assert_eq!(result.signals[0].subject, "quota-pause");
    }
}

#[test]
fn feeder_delivers_one_pool_alert_with_the_capacity_count() {
    for (decision, count) in [("idle", 0), ("spawned", 2)] {
        let mut probe = FakeProbe::default();
        let row = serde_json::json!({
            "decision": decision,
            "codex_pool": {"alert": {"windows": ["5h"], "startable_runs": count}},
        });
        probe.file(EVENTS, 7, 10_000, format!("{row}\n"));
        let alert = check("feeder.error", &probe, 10_000, Value::Null);
        assert_eq!(alert.signals.len(), 1);
        assert_eq!(alert.signals[0].subject, "codex-pool-underuse");
        assert_eq!(alert.signals[0].evidence["startable_runs"], count);
        assert!(check("feeder.error", &probe, 10_100, alert.data)
            .signals
            .is_empty());
    }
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

/// Registry failure leaves the independent feeder observations available.
#[test]
fn malformed_registry_preserves_errors_silence_and_holds() {
    let config = tempfile::tempdir().unwrap();
    let registry = config.path().join("plangraph/hosts.json");
    std::fs::create_dir_all(registry.parent().unwrap()).unwrap();
    std::fs::write(registry, "{").unwrap();
    let env = [(
        "XDG_CONFIG_HOME".into(),
        config.path().display().to_string(),
    )]
    .into();
    let mut probe = FakeProbe::default();
    probe.file(
        EVENTS,
        7,
        100,
        "{\"decision\":\"refused\",\"error\":true,\"reason\":\"registry unreadable\"}\n",
    );
    probe.file("/fixture/.local/state/plangraph/quota-pause", 1, 100, "");
    probe.commands.insert(
        "systemctl --user is-enabled pg-feeder.timer".into(),
        (0, "enabled".into()),
    );
    let idle = serde_json::json!({"offset":0,"streak":0,"idle_places":{
        "fixture":{"at":90,"since":0,"ready":true,"free":2}}});
    let errors = check_with_env("feeder.error", &probe, 100, idle, &env);
    assert!(errors
        .signals
        .iter()
        .any(|signal| signal.severity == Severity::Warn));
    assert!(!errors.complete);
    assert!(errors.blind.is_some());
    assert_eq!(errors.data["idle_places"], serde_json::json!({}));
    let prior = serde_json::json!({"offset":0,"streak":0,"watching_since":100});
    let silent = check_with_env("feeder.silent", &probe, 100_000, prior, &env);
    assert_eq!(silent.signals[0].severity, Severity::Urgent);
    let held = check_with_env("hold.unowned", &probe, 100, Value::Null, &env);
    assert_eq!(held.signals[0].subject, "quota-pause");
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

/// A cursor stored under a former name is cleared by the computer's event under its id.
#[test]
fn a_stored_idle_row_under_a_former_name_is_cleared_under_the_id() {
    let mut probe = FakeProbe::default();
    let [_, (former, id), ..] = crate::feeder::FORMER_HOST_NAMES;
    let now = 100_000;
    let at = chrono::DateTime::from_timestamp(now, 0)
        .unwrap()
        .to_rfc3339();
    let event = serde_json::json!({"host":id,"at":at,"decision":"idle",
        "capacity":{"new_writers_allowed":0}});
    probe.file(EVENTS, 7, now, format!("{event}\n"));
    let prior = serde_json::json!({"offset":0,"streak":0,"idle_places":{
        (former):{"at":now - 10,"since":now - 1_000,"ready":true,"free":2,"host":former}}});
    let result = check("feeder.error", &probe, now, prior);
    assert!(result.signals.is_empty(), "{:?}", result.signals);
    assert_eq!(result.data["idle_places"], serde_json::json!({}));
}

/// Idle places a computer records under its former name extend the span of its id.
#[test]
fn idle_places_of_a_former_host_name_belong_to_the_current_computer() {
    let row = |host, at| {
        serde_json::json!({"host":host,"at":at,"decision":"refused",
            "capacity":{"new_writers_allowed":2}})
    };
    let mut cursor = super::feeder::Cursor::default();
    let [_, (former, id), ..] = crate::feeder::FORMER_HOST_NAMES;
    let known = crate::feeder::KnownNames::new();
    let mut observe = |row| super::feeder::observe_idle_places(&mut cursor, &row, &known);
    observe(row(former, "2026-01-01T00:00:00Z"));
    observe(row(id, "2026-01-01T00:04:00Z"));
    assert_eq!(cursor.idle_places.len(), 1);
    let span = &cursor.idle_places[id];
    assert_eq!(
        span["at"].as_i64().unwrap() - span["since"].as_i64().unwrap(),
        240
    );
}

/// The span under the current name starts soon after the last sample under the former one, so it
/// continues that span, however long it has run since.
#[test]
fn an_idle_span_continues_across_a_change_of_name() {
    let [_, (former, id), ..] = crate::feeder::FORMER_HOST_NAMES;
    let row = |since, at| serde_json::json!({"since":since,"at":at});
    let stored = [
        (id.to_owned(), row(10_120, 10_480)),
        (former.to_owned(), row(9_000, 10_000)),
    ];
    let known = crate::feeder::KnownNames::new();
    let rows = super::alpha::current_idle_rows(stored, &known);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[id]["since"], 9_000);
}

/// A measured shortage of a drive is a routine disk refusal, one streak whatever it measured.
#[test]
fn a_disk_shortage_counts_toward_the_stall_and_not_as_a_refusal() {
    let events: String = (0..30)
        .map(|free| {
            format!(
                "{}\n",
                serde_json::json!({"decision":"refused","capacity":{"running_writers":0},
                    "reason":format!("disk_low: no work mount ({free} GB free, 60 GB asked)")})
            )
        })
        .collect();
    let mut probe = FakeProbe::default();
    probe.file(EVENTS, 1, 100, &events);
    let stuck = check("feeder.stuck", &probe, 100, Value::Null);
    assert_eq!(stuck.signals.len(), 1, "{:?}", stuck.signals);
    assert_eq!(stuck.signals[0].subject, "disk_low");
    assert_eq!(stuck.signals[0].evidence["consecutive"], 30);
    let refusal = check("feeder.refusal", &probe, 100, Value::Null);
    assert!(refusal.signals.is_empty(), "{:?}", refusal.signals);
}
