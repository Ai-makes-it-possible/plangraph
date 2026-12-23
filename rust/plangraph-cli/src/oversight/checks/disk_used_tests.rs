use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe::Disk;
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;

/// Directories of 1 to 6 GiB measured on device 1, where the fake probe puts `/`.
fn marks() -> String {
    let directories: Vec<_> = (1u64..=6)
        .map(|size| json!({"path": format!("/root-{size}"), "bytes": size << 30}))
        .collect();
    json!({"1": {"free":14, "total":100, "measured_at":0, "directories":directories}}).to_string()
}

fn observe(marks: Option<&str>, free: u64) -> Observation {
    observe_at(marks, free, 0, Value::Null)
}

fn observe_at(marks: Option<&str>, free: u64, now: i64, prior: Value) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == ID).unwrap();
    let mut probe = FakeProbe {
        disk: Some(Disk { free, total: 100 }),
        ..Default::default()
    };
    probe.file("/", 2, 0, "");
    if let Some(marks) = marks {
        probe.file("/state/disk-watermarks.json", 3, 0, marks);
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
        prior,
        now,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

#[test]
fn a_root_filesystem_at_86_percent_raises_one_alert_with_five_consumers() {
    let marks = marks();
    assert!(
        observe(Some(&marks), 15).signals.is_empty(),
        "85% is not above"
    );
    let seen = observe(Some(&marks), 14);
    assert_eq!(seen.signals.len(), 1);
    let signal = &seen.signals[0];
    assert_eq!(signal.severity, Severity::Urgent);
    assert!(signal.summary.contains("86% used"), "{}", signal.summary);
    assert!(
        signal.summary.contains("/root-6 6 GiB"),
        "{}",
        signal.summary
    );
    assert!(
        signal.summary.contains("/root-2 2 GiB"),
        "{}",
        signal.summary
    );
    assert!(!signal.summary.contains("/root-1 "), "{}", signal.summary);
    assert_eq!(signal.evidence["consumers"].as_array().unwrap().len(), 5);
}

#[test]
fn a_full_root_without_a_measurement_still_alerts() {
    let seen = observe(None, 1);
    assert_eq!(seen.signals.len(), 1);
    assert!(seen.signals[0].summary.contains("consumers not measured"));
}

#[test]
fn a_later_measurement_raises_its_own_alert_and_an_old_one_is_not_named() {
    let marks = marks();
    let bare = observe(None, 1);
    assert_eq!(bare.signals[0].subject, "root-unmeasured");
    let named = observe_at(Some(&marks), 1, 300, bare.data);
    assert_eq!(named.signals[0].subject, "root");

    // A row that hygiene stopped renewing names nothing, and opens no third alert.
    let stale = observe_at(Some(&marks), 1, 7201, named.data);
    assert_eq!(stale.signals[0].subject, "root");
    assert!(stale.signals[0].summary.contains("consumers not measured"));
}

#[test]
fn five_long_paths_all_fit_the_summary() {
    let rows: Vec<_> = (1u64..=5)
        .map(|size| (format!("/{}/root-{size}", "deep/".repeat(20)), size << 40))
        .collect();
    let line = summary(99, &rows);
    assert!(line.chars().count() <= 200, "{line}");
    for size in 1..=5 {
        assert!(line.contains(&format!("root-{size} ")), "{line}");
    }
}
