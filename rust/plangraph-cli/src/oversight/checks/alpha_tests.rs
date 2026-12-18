use super::*;

/// A conflict is reportable even in a writer record with no end timestamp.
#[test]
fn review_regression_untimed_alpha_conflict() {
    for at in [json!(null), json!(0)] {
        let mut row = json!({"writer":"abc", "state":"conflict", "at":at});
        assert!(head_alarm(&row, 1_000).is_some(), "{row}");
        row["state"] = json!("pending");
        assert!(head_alarm(&row, 1_000).is_none(), "{row}");
    }
}

/// A damaged historical row leaves valid conflicts visible and coverage incomplete.
#[test]
fn review_regression_alpha_keeps_observations_from_valid_records() {
    use crate::oversight::{config::Check, probe_fake::FakeProbe};
    use pg_worker_core::git_test_support::command;

    let home = tempfile::tempdir().unwrap();
    let repo = home.path();
    assert!(command(repo)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    let state = repo.join(".local/state/plangraph/runs");
    for (name, record) in [
        ("run-corrupt", "{"),
        ("run-no-head", r#"{"alpha":{"state":"conflict"}}"#),
        (
            "run-red",
            r#"{"alpha":{"state":"conflict","writer":"conflicting-head","verification":{"state":"red"}}}"#,
        ),
    ] {
        let path = state.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("record.json"), record).unwrap();
    }
    let registry = repo.join(".config/plangraph/hosts.json");
    std::fs::create_dir_all(registry.parent().unwrap()).unwrap();
    std::fs::write(&registry, "{").unwrap();
    let observation = evaluate(&Context {
        check: &Check::test(ID, 60),
        probe: &FakeProbe::default(),
        home: repo,
        env: &std::collections::BTreeMap::from([(
            "PG_ALPHA_REPO".into(),
            repo.to_string_lossy().into(),
        )]),
        prior: Value::Null,
        now: 1000,
        heartbeat_age: None,
        config: &crate::oversight::config::Config::parse(crate::oversight::config::BUILTIN)
            .unwrap(),
        host: "fixture",
        roles: &Default::default(),
    })
    .unwrap();
    assert!(!observation.complete);
    assert!(observation.blind.is_some());
    assert_eq!(observation.signals.len(), 1);
    assert_eq!(observation.signals[0].subject, "conflicting-head");
}

#[test]
fn reports_a_head_and_writer_places_after_fifteen_minutes() {
    let row = json!({"writer": "abc", "before": "def", "state": "conflict", "at": 100});
    assert!(
        head_alarm(&row, 999).is_some(),
        "the merge conflict is an immediate finding"
    );
    let row = json!({"writer": "abc", "state": "pending", "at": 100});
    assert!(head_alarm(&row, 999).is_none());
    let alarm = head_alarm(&row, 1060).unwrap();
    assert!(alarm.summary.contains("16 min"));
    let row = json!({"since":100,"at":1060,"ready":true,"free":2});
    let alarm = idle_alarm(&row, 1060).unwrap();
    assert!(alarm.summary.contains("2 writer places"));
    assert!(
        idle_alarm(&row, 1500).is_none(),
        "the capacity sample is stale"
    );
}

/// A continuously unused ready worker is visible while another worker is at capacity.
#[test]
fn ready_idle_host_is_reported_after_thirty_minutes_of_imbalance() {
    let row = json!({"since":100,"at":1899,"ready":true,"free":6,"host":"fixture-a","loaded_host":"fixture-b"});
    assert!(idle_alarm(&row, 1899).is_none());
    let mut row = row;
    row["at"] = json!(1900);
    let alarm = idle_alarm(&row, 1900).unwrap();
    assert_eq!(alarm.subject, "writer-places:fixture-a");
    assert!(alarm.summary.contains("fixture-b"), "{}", alarm.summary);
}
