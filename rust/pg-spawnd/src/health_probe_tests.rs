use super::*;

/// The rollout probe performs no historical reads, while explicit reports still validate them.
#[test]
fn health_probe_skips_history_but_reports_still_read_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("runs")).unwrap();
    std::fs::create_dir(dir.path().join("evidence")).unwrap();
    let history = dir.path().join("evidence/outcomes-2026-01.jsonl");
    std::fs::File::create(&history)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let state = dir.path().to_str().unwrap();
    let mut out = Vec::new();
    let probe = ["probe", "--state", state, "--json"].map(String::from);
    execute(probe.to_vec(), &mut out).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&out).unwrap(),
        json!({"ok": true})
    );
    let report = [
        "report",
        "--state",
        state,
        "--since",
        "2026-01-01T00:00:00Z",
        "--until",
        "2026-02-01T00:00:00Z",
        "--json",
    ];
    assert!(execute(report.map(String::from).to_vec(), &mut Vec::new()).is_err());
    std::fs::remove_file(history).unwrap();
    persist_run(
        dir.path(),
        "fixture",
        &json!({
            "run_id": "run-fixture", "role": "research", "status": "completed",
            "started": timestamp("2026-01-10T00:00:00Z").unwrap(),
            "ended": timestamp("2026-01-10T00:01:00Z").unwrap(),
            "attempts": [{
                "outcome": "OK", "duration_s": 60,
                "ts": timestamp("2026-01-10T00:01:00Z").unwrap()
            }]
        }),
    );
    let mut out = Vec::new();
    execute(report.map(String::from).to_vec(), &mut out).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&out).unwrap()["totals"]["launches"],
        1
    );
    std::fs::remove_dir_all(dir.path().join("runs")).unwrap();
    std::fs::write(dir.path().join("runs"), "").unwrap();
    let error = execute(probe.to_vec(), &mut Vec::new()).unwrap_err();
    assert!(error.contains("runs"), "{error}");
}
