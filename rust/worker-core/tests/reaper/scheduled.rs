//! Run the timer's exact command and verify its unit ordering.
use std::{fs, process::Command};

/// Lock contention skips a pass, while unavailable pins still fail the unit.
#[test]
fn scheduled_hand_writer_sweep_distinguishes_contention_from_missing_authority() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    let pins = state.join("pins.json");
    fs::write(&pins, br#"["invalid-relative-pin"]"#).unwrap();
    let held = pg_worker_core::lockfile::try_lock(&state.join("automatic-reap.lock"))
        .unwrap()
        .unwrap();
    let pass = || {
        let result = Command::new(env!("CARGO_BIN_EXE_pg-worktree-sweep"))
            .env("HOME", state)
            .env("XDG_CONFIG_HOME", state)
            .env("PG_PINS", &pins)
            .env("PLANGRAPH_SPAWN_STATE", state)
            .env("PLANGRAPH_HAND_WRITER_ROOTS", state)
            .arg("--reap-hand-writers")
            .output()
            .unwrap();
        let summary = String::from_utf8(result.stdout).unwrap();
        let row: serde_json::Value =
            serde_json::from_str(summary.trim().strip_prefix("hand-writer-reap ").unwrap())
                .unwrap();
        (result.status, row)
    };
    let (status, row) = pass();
    assert!(status.success(), "{status}: {row}");
    assert!(row["error"].is_null(), "{row}");
    assert_eq!(row["kept"][0], "another automatic cleanup is running");
    drop(held);

    let (status, row) = pass();
    assert!(!status.success(), "{status}: {row}");
    assert_eq!(row["error"], "pins must be absolute paths");
}

/// Run hand-writer cleanup first so a failing worktree sweep cannot skip it.
#[test]
fn scheduled_hand_writer_cleanup_is_a_service_pre_start() {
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
