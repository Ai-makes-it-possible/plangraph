//! Run the timer's exact command and verify its unit ordering.
use std::{
    fs,
    path::Path,
    process::{Command, ExitStatus},
};

/// Invoke the timer command with fixture state and its default report-only setting.
fn scheduled_pass(state: &Path, roots: &Path, pins: &Path) -> (ExitStatus, serde_json::Value) {
    let result = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"))
        .env("HOME", state)
        .env("XDG_CONFIG_HOME", state)
        .env("PG_PINS", pins)
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env("PLANGRAPH_HAND_WRITER_ROOTS", roots)
        .env_remove("PLANGRAPH_HAND_WRITER_APPLY")
        .arg("--reap-hand-writers")
        .output()
        .unwrap();
    let summary = String::from_utf8(result.stdout).unwrap();
    let row =
        serde_json::from_str(summary.trim().strip_prefix("hand-writer-reap ").unwrap()).unwrap();
    (result.status, row)
}

/// Lock contention skips a pass, while unavailable pins still fail the unit.
#[test]
fn scheduled_hand_writer_reaper_distinguishes_contention_from_missing_authority() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let pins = state.join("pins.json");
    fs::write(&pins, br#"["invalid-relative-pin"]"#).unwrap();
    let held = pg_worker_core::lockfile::try_lock(&state.join("automatic-reap.lock"))
        .unwrap()
        .unwrap();
    let (status, row) = scheduled_pass(state, state, &pins);
    assert!(status.success(), "{status}: {row}");
    assert!(row["error"].is_null(), "{row}");
    assert_eq!(row["kept"][0], "another automatic cleanup is running");
    drop(held);

    let (status, row) = scheduled_pass(state, state, &pins);
    assert!(!status.success(), "{status}: {row}");
    assert_eq!(row["error"], "pins must be absolute paths");
}

/// The service runs hand-writer cleanup as pre-start, followed by the approval report.
#[test]
fn scheduled_hand_writer_reaper_is_a_service_pre_start() {
    let unit = include_str!("../../../../deploy/systemd/pg-worktree-sweep.service");
    let commands: Vec<_> = unit
        .lines()
        .filter(|line| line.starts_with("ExecStart"))
        .collect();
    assert_eq!(commands.len(), 2);
    assert!(
        commands[0].starts_with("ExecStartPre=") && commands[0].ends_with(" --reap-hand-writers"),
        "{commands:?}"
    );
    assert!(
        commands[1].starts_with("ExecStart=") && commands[1].ends_with(" --reap"),
        "{commands:?}"
    );
}

/// A branch probe that fails on a broken checkout surfaces in JSON and the exit status.
#[test]
fn scheduled_hand_writer_reaper_reports_unavailable_branch_authority() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let pins = state.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let roots = state.join("writers");
    let clone = roots.join("broken");
    fs::create_dir_all(&clone).unwrap();
    let output = pg_worker_core::git_test_support::command(&clone)
        .args(["init", "-b", "topic"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::write(clone.join(".git/HEAD"), "invalid HEAD\n").unwrap();

    let (status, row) = scheduled_pass(state, &roots, &pins);
    assert!(!status.success(), "{row}");
    let error = row["error"].as_str().unwrap();
    assert!(
        error.starts_with(&format!(
            "{}: checkout branch unavailable:",
            clone.display()
        )),
        "{row}"
    );
    assert!(clone.exists(), "{row}");
}

/// Initial scheduled passes advertise report-only mode until explicitly enabled.
#[test]
fn scheduled_hand_writer_reaper_defaults_to_report_only() {
    for apply in [None, Some("yes"), Some("1")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"));
        command
            .env_remove("PLANGRAPH_HAND_WRITER_ROOTS")
            .env_remove("PLANGRAPH_HAND_WRITER_APPLY")
            .arg("--reap-hand-writers");
        if let Some(value) = apply {
            command.env("PLANGRAPH_HAND_WRITER_APPLY", value);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let summary = String::from_utf8(output.stdout).unwrap();
        let row: serde_json::Value =
            serde_json::from_str(summary.trim().strip_prefix("hand-writer-reap ").unwrap())
                .unwrap();
        assert_eq!(row["report_only"], apply != Some("1"), "{row}");
        assert_eq!(row["would_remove"], serde_json::json!([]), "{row}");
    }
}

/// A broken receipt keeps its clone, fails the report and leaves the next clone inspectable.
#[test]
fn scheduled_hand_writer_reaper_keeps_bad_receipt_and_continues() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let roots = state.join("writers");
    let pins = state.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let broken = roots.join("broken");
    let parked = broken.join(".git/plangraph-output-reclaim/output");
    fs::create_dir_all(&parked).unwrap();
    let sibling = roots.join("sibling");
    fs::create_dir(&sibling).unwrap();

    let (status, row) = scheduled_pass(state, &roots, &pins);
    let kept = row["kept"].as_array().unwrap();
    for path in [&broken, &sibling] {
        assert!(
            kept.iter().any(|entry| entry
                .as_str()
                .unwrap()
                .starts_with(&format!("{}:", path.display()))),
            "{row}"
        );
    }
    assert!(!status.success(), "{row}");
    assert!(row["error"].as_str().unwrap().contains("parked output"));
    assert!(parked.is_dir());
}
