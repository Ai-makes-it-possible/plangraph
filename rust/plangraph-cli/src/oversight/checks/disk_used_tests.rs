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
    json!({"1": {"free":14, "total":100, "directories":directories}}).to_string()
}

fn observe(marks: Option<&str>, free: u64) -> Observation {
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
        prior: Value::Null,
        now: 0,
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
