use super::*;

/// The adapter is shared with the telemetry ingestion; ci-watch keeps what it emits.
#[test]
fn shared_adapter_preserves_attempt_projection() {
    let temp = tempfile::tempdir().unwrap();
    let mut gh = Fixture::new();
    gh.runs[0]["run_attempt"] = json!(2);
    let mut late = gh.runs[0].clone();
    late["id"] = json!(999);
    late["head_sha"] = json!("superseded");
    gh.runs.push(late);
    let flakes = BTreeMap::from([("seat_pool::tests::broken".into(), "plangraph:F".into())]);
    scan(&mut gh, "o/r", temp.path(), &flakes, false, |_| Ok(false)).unwrap();
    let emitted: Vec<_> = tasks(temp.path())
        .iter()
        .map(|task| (task.head.clone(), task.pr))
        .collect();
    assert_eq!(emitted, [("pr-42".to_string(), Some(42))]);
    assert!(gh.reruns.is_empty());
}
