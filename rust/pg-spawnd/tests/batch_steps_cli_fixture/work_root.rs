//! A batch-steps run records its checkout under the host's one work root.
use super::*;

#[test]
fn batch_steps_records_its_checkout_under_the_work_root() {
    let fixture = Fixture::new();
    let root = fixture.root().canonicalize().unwrap();
    let build = root.join("build-mount");
    let drive = root.join("drive");
    fs::create_dir(&build).unwrap();
    fs::create_dir_all(drive.join("plangraph/worktrees")).unwrap();
    let direct = real_batch_steps_command(&fixture);
    bind_fixture_admission(&fixture);
    let mut command = registered_batch_steps_command(&direct, &fixture);
    pg_worker_core::executable_test_support::write_private_executable(
        fixture.root().join("bin/mountpoint"),
        "#!/bin/sh\nexit 0\n",
    );
    command
        .env("PLANGRAPH_BUILD_MOUNTS", &build)
        .env("PG_TEST_BUILD_MOUNT", &build)
        .env("PLANGRAPH_WORKTREE_MOUNTS", &drive);
    let first = command.output().unwrap();
    let record = fixture.request().with_file_name("record.json");
    let row: serde_json::Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(
        row["cwd"],
        serde_json::json!(drive.join("plangraph/worktrees/repo/runs/run-fixture")),
        "{first:?}"
    );
}
