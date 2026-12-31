use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;

fn observe(record: Option<Value>, now: i64) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == ID).unwrap();
    let mut probe = FakeProbe::default();
    if let Some(record) = record {
        probe.file("/state/disk-build-pressure.json", 3, 0, record.to_string());
    }
    let env = [("PLANGRAPH_SPAWN_STATE".to_owned(), "/state".to_owned())].into();
    let roles = BTreeSet::new();
    let ctx = Context {
        check,
        config: &config,
        probe: &probe,
        env: &env,
        home: std::path::Path::new("/nonexistent"),
        host: "build",
        roles: &roles,
        prior: Value::Null,
        now,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

fn stopped(last_at: i64, since: &[(&str, i64)]) -> Value {
    let since: serde_json::Map<_, _> = since
        .iter()
        .map(|(id, at)| (id.to_string(), json!(at)))
        .collect();
    json!({"devices": {}, "stopped_builds": {"boot": "b", "last_at": last_at, "since": since,
        "alerted": false, "pending": []}})
}

#[test]
fn builds_stopped_for_more_than_ten_minutes_raise_one_urgent_alert() {
    let seen = observe(Some(stopped(2000, &[("a", 1000), ("b", 1300)])), 2010);
    assert_eq!(seen.signals.len(), 1);
    let signal = &seen.signals[0];
    assert_eq!(signal.severity, Severity::Urgent);
    assert!(signal.summary.contains("2 builds") && signal.summary.contains("16 minutes"));
}

#[test]
fn a_short_hold_no_hold_a_stale_record_and_no_record_raise_nothing() {
    assert!(
        observe(Some(stopped(2000, &[("a", 1400)])), 2010)
            .signals
            .is_empty(),
        "600 s is not more"
    );
    assert!(observe(Some(stopped(2000, &[])), 2010).signals.is_empty());
    assert!(observe(Some(stopped(1000, &[("a", 0)])), 2010)
        .signals
        .is_empty());
    assert!(observe(None, 2010).signals.is_empty());
}
