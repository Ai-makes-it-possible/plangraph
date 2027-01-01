//! Exercise scheduled eviction with an isolated process inventory.
use super::sweep_at_for_tests;
use pg_worker_core::{
    cargo_pool::lease_file_path, cargo_run_target::acquire_run_target, disk_hygiene::Report,
    host_command::capture_with_environment,
};
use std::{
    fs,
    process::Command,
    time::{Duration, SystemTime},
};

/// Keep the real Linux process scanner separate from other fixture threads' open files.
pub(super) fn check() {
    const TEST: &str = "the_sweep_keeps_a_live_runs_target_and_removes_a_dead_ones";
    const ISOLATED: &str = "PG_TEST_IDLE_CARGO_SWEEP";
    if cfg!(target_os = "linux") && std::env::var_os(ISOLATED).is_none() {
        let child = capture_with_environment(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--test-threads=1", "--nocapture"])
                .env(ISOLATED, "1"),
            Duration::from_secs(60),
        )
        .expect("run idle sweep in an isolated test process");
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let state = tmp.path().join("state");
    let live = acquire_run_target(&primary, "run-live", u64::MAX).unwrap();
    let dead = acquire_run_target(&primary, "run-dead", u64::MAX).unwrap();
    let running = acquire_run_target(&primary, "run-running", u64::MAX).unwrap();
    let (dead_path, running_path) = (dead.path.clone(), running.path.clone());
    drop(dead);
    drop(running);
    let receipt = lease_file_path(&dead_path).unwrap();
    fs::write(&receipt, "left by a stopped writer").unwrap();
    for (id, status) in [
        ("run-dead", "failed"),
        ("run-live", "running"),
        ("run-running", "running"),
    ] {
        let dir = state.join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("record.json"),
            format!("{{\"status\":\"{status}\"}}"),
        )
        .unwrap();
    }
    let day = |days: u64| SystemTime::now() + Duration::from_secs(days * 24 * 3600 + 60);
    let mut report = Report::default();
    sweep_at_for_tests(&primary, Some(&state), true, day(0), &mut report).unwrap();
    assert!(
        dead_path.exists() && running_path.exists(),
        "recent targets stay"
    );
    let two_hours = SystemTime::now() + Duration::from_secs(2 * 3600);
    sweep_at_for_tests(&primary, Some(&state), true, two_hours, &mut report).unwrap();
    assert!(
        dead_path.exists(),
        "a known terminal run keeps its resumable target"
    );
    sweep_at_for_tests(&primary, Some(&state), false, day(1), &mut report).unwrap();
    assert!(dead_path.exists() && receipt.exists());
    sweep_at_for_tests(&primary, Some(&state), true, day(1), &mut report).unwrap();
    assert!(
        !dead_path.exists(),
        "a terminal run's idle target is removed: {report:?}"
    );
    assert!(running_path.exists(), "an unfinished run keeps its target");
    assert!(
        !receipt.exists(),
        "applied removal also retires the dead lease receipt"
    );
    assert!(live.path.exists(), "a held target is never removed");
    sweep_at_for_tests(&primary, Some(&state), true, day(3), &mut report).unwrap();
    assert!(
        running_path.exists(),
        "an unfinished run keeps its target past the terminal grace"
    );
    fs::write(
        state.join("runs/run-running/record.json"),
        r#"{"status":"failed"}"#,
    )
    .unwrap();
    sweep_at_for_tests(&primary, Some(&state), true, day(3), &mut report).unwrap();
    assert!(
        !running_path.exists(),
        "an idle target of a now-terminal run goes: {report:?}"
    );
    assert!(live.path.exists(), "a held target is never removed");

    // One unreadable owner file skips its own target, not the cleanup of the others.
    let broken = acquire_run_target(&primary, "run-broken", u64::MAX).unwrap();
    let late = acquire_run_target(&primary, "run-late", u64::MAX).unwrap();
    let (broken_path, late_path) = (broken.path.clone(), late.path.clone());
    drop(broken);
    drop(late);
    fs::write(broken_path.join(".pg-writer-owner"), "not a run id").unwrap();
    let dir = state.join("runs/run-late");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("record.json"), r#"{"status":"failed"}"#).unwrap();
    sweep_at_for_tests(&primary, Some(&state), true, day(6), &mut report)
        .expect("a bad owner file is skipped");
    assert!(broken_path.exists(), "a target with a bad owner stays");
    assert!(!late_path.exists(), "the other idle target still goes");
}
