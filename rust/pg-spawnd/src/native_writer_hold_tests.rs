use super::cargo_admission;
use pg_worker_core::disk_pressure::{record, Limits};
use serde_json::json;
use std::{os::unix::fs::MetadataExt, process::Command};

const CHILD: &str = "PG_TEST_RESUME_HOLD_WORKTREE";
const GB: u64 = 1_000_000_000;
const NAME: &str = "resume_admission_refuses_a_held_worktree_drive";

/// A resume is refused by a hold on the drive of the worktree its record names, though its
/// target and temp folder lie on drives that are not held.
#[test]
fn resume_admission_refuses_a_held_worktree_drive() {
    if let Some(cwd) = std::env::var_os(CHILD) {
        let record = json!({"cwd": cwd.to_str().unwrap(), "host": "fixture-host"});
        let error = cargo_admission(None, true, &record).unwrap_err();
        assert!(error.contains("build hold on device"), "{error}");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir_in("/dev/shm").unwrap();
    let held = worktree.path().metadata().unwrap().dev();
    assert_ne!(
        held,
        temp.path().metadata().unwrap().dev(),
        "the fixture needs two filesystems"
    );
    let state = temp.path().join("state");
    record(
        &state,
        100,
        [(held, 4 * GB)].into(),
        Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap(),
    )
    .unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .arg(NAME)
        .env(CHILD, worktree.path())
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .env("TMPDIR", temp.path())
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}
