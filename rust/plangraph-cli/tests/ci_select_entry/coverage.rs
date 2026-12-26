use super::selection::{select, SUITES};
use serde_json::json;
use std::process::Command;

/// A full selection with green Linux jobs and skipped Windows jobs has only partial coverage.
#[test]
fn ci_select_merge_receipt_names_skipped_windows() {
    let mut needs = json!({"select":{"result":"success","outputs":{"full":"true"}}});
    for job in SUITES.into_iter().chain([
        "helper",
        "rust-test",
        "rust-lint",
        "rust-cross",
        "rust-worker-guard",
        "postgres-fixtures",
    ]) {
        needs[job]["result"] = json!("success");
    }
    for job in ["rust-windows", "rust-windows-core"] {
        needs[job]["result"] = json!("skipped");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "ci",
            "main-coverage",
            "--run-id",
            "42",
            "--attempt",
            "2",
            "--needs",
            &needs.to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let description = String::from_utf8(output.stdout).unwrap();
    assert!(description.starts_with("selected run 42 attempt 2 suites "));
    for job in ["rust-windows", "rust-windows-core"] {
        assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("{job}: skipped")));
    }

    let temp = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let runs = json!({"workflow_runs": [{"id": 42, "run_attempt": 2, "event": "merge_group",
        "head_sha": head, "head_branch": "main", "repository": {"id": 7}, "head_repository": {"id": 7},
        "status": "completed", "conclusion": "success", "run_started_at": chrono::Utc::now().to_rfc3339(),
        "path": ".github/workflows/tests.yml"}]});
    let statuses = json!([{"context": "ci-main-coverage", "state": "success", "creator": {"id": 41898282},
        "description": description.trim_end()}]);
    super::write(temp.path(), "runs.json", &runs.to_string());
    for data in [statuses.to_string(), "{unreadable receipt".into()] {
        super::write(temp.path(), "statuses.json", &data);
        let outputs = select(
            temp.path(),
            &[
                "--event",
                "schedule",
                "--head-ref",
                "main",
                "--head",
                &head,
                "--runs",
                "runs.json",
                "--statuses",
                "statuses.json",
                "--repo-id",
                "7",
            ],
        );
        assert_eq!(outputs["full"], "true");
        assert_eq!(outputs["windows-required"], "true");
        assert!(!outputs.contains_key("schedule-idle"));
    }
}

/// The receipt names each unavailable suite even when the selector asked for all of them.
#[test]
fn ci_select_receipt_reports_missing_cancelled_and_failed_jobs() {
    let needs = json!({
        "select": {"outputs":{"full":"true"}},
        "rust-windows": {"result":"cancelled"},
        "rust-windows-core": {"result":"failure"}
    });
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "ci",
            "main-coverage",
            "--run-id",
            "42",
            "--attempt",
            "2",
            "--needs",
            &needs.to_string(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report = String::from_utf8(output.stderr).unwrap();
    for line in [
        "browser: missing",
        "rust-windows: cancelled",
        "rust-windows-core: failure",
    ] {
        assert!(report.contains(line), "{report}");
    }
}
