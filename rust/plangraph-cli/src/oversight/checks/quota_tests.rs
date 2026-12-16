use super::quota::{evaluate, project, Sample};
use crate::oversight::finding::Severity;
use crate::oversight::{config, probe_fake::FakeProbe};
use serde_json::json;

#[test]
fn runway_below_reset_fires() {
    let first = Sample {
        at: 10_000,
        used: 20.0,
        reset: 31_600,
        cohort: vec!["a".into()],
    };
    let latest = Sample {
        at: 20_800,
        used: 80.0,
        ..first.clone()
    };
    let finding = project("codex", "5h", &[first, latest], 20_800).unwrap();
    assert_eq!(finding.severity, Severity::Urgent);
    assert_eq!(finding.evidence["runway_hours"], 1.0);
}

/// Measurable windows are usable while an unreadable window retains its samples.
#[test]
fn partial_quota_read_preserves_history_and_reports_blindness() {
    let mut probe = FakeProbe::default();
    let sample = json!({"at":1000,"used":10.0,"reset":3000,"cohort":["fixture"]});
    let now = 1100;
    let report = json!({"pool":"codex","status":"ok","windows":[
        {"window":"weekly"},
        {"window":"hourly","observed_at_ns":1_100_000_000_000_i64,"used_pct":99.0,
         "reset_at":3000,"accounts":[{"account":"fixture"}]}
    ]});
    probe.commands.insert(
        "/fixture/.local/bin/plangraph quota pool".into(),
        (0, report.to_string()),
    );
    let mut check = config::Check::test("quota.runway", 60);
    check.limit = 3600;
    let observation = evaluate(&super::Context {
        check: &check,
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe: &probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: json!({"weekly":[sample.clone()],"hourly":[sample.clone()]}),
        now,
        heartbeat_age: None,
    })
    .unwrap();
    assert!(!observation.complete);
    assert!(observation.blind.is_some());
    assert_eq!(observation.data["weekly"], json!([sample]));
    assert_eq!(observation.signals.len(), 1);
}
