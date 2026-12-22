//! Exercise Cargo step execution, harness summaries and observed lock waits.
use super::*;
use crate::fast_checks::{retry, step};

#[test]
fn rust_test_steps_require_a_positive_test_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&worktree).unwrap();
    let lease = resolve_cargo_target(
        &worktree,
        &tmp.path().join("cache/cargo-target"),
        "fc-test-count",
        TEST_WAIT,
        &None,
    )
    .unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = executable_test_support::write_script(
        &bin,
        "cargo",
        "#!/bin/sh\nprintf '%s\\n' \"$TEST_OUTPUT\"\n",
    );
    for args in [
        &["test"][..],
        &["run", "--", "cargo", "test"][..],
        &["+stable", "test"][..],
        &["--locked", "test"][..],
        &["-C", "dir", "test"][..],
    ] {
        for (text, succeeds) in [
            ("test result: ok. 0 passed; 0 failed; 6 ignored", false),
            ("cargo finished successfully", false),
            (
                "test result: ok. 0 passed; 0 failed\ntest result: ok. 2 passed; 0 failed",
                true,
            ),
        ] {
            let status = run_step_with_state(
                Command::new(&fake).args(args).env("TEST_OUTPUT", text),
                fake.to_str().unwrap(),
                &lease,
                None,
                &mut Vec::new(),
            )
            .unwrap();
            assert_eq!(status.success(), succeeds, "{args:?} {text}");
        }
    }
}

#[test]
fn a_failing_cargo_test_exits_101_with_its_failure_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&worktree).unwrap();
    let lease = resolve_cargo_target(
        &worktree,
        &tmp.path().join("cache/cargo-target"),
        "fc-test-101",
        TEST_WAIT,
        &None,
    )
    .unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = executable_test_support::write_script(
        &bin,
        "cargo",
        "#!/bin/sh\nprintf 'test one ... FAILED\\ntest result: FAILED. 0 passed; 1 failed\\n'\nprintf 'error: test failed, to rerun pass `-p pkg --lib`\\n' >&2\nexit 101\n",
    );
    let mut failures = Vec::new();
    let status = run_step_with_state(
        Command::new(&fake).args(["test", "-p", "pkg"]),
        fake.to_str().unwrap(),
        &lease,
        None,
        &mut failures,
    )
    .unwrap();
    assert_eq!(status.code(), Some(101));
    assert_eq!(failures, ["rust pkg/lib one"]);
    let step = step("pkg/unit/test", &["cargo", "test"]);
    assert!(retry::is_test_failure(&step, status.code()));
}

#[test]
fn a_package_without_tests_cannot_hide_behind_a_sibling() {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&worktree).unwrap();
    let lease = resolve_cargo_target(
        &worktree,
        &tmp.path().join("cache/cargo-target"),
        "fc-test-packages",
        TEST_WAIT,
        &None,
    )
    .unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = executable_test_support::write_script(
        &bin,
        "cargo",
        "#!/bin/sh\ncase \"$*\" in *empty*) echo 'test result: ok. 0 passed; 0 failed';; *) echo 'test result: ok. 3 passed; 0 failed';; esac\n",
    );
    let run = |packages: &[&str]| {
        let mut command = Command::new(&fake);
        command.arg("test");
        for package in packages {
            command.args(["-p", package]);
        }
        run_step_with_state(
            &mut command,
            fake.to_str().unwrap(),
            &lease,
            None,
            &mut Vec::new(),
        )
        .unwrap()
    };
    assert!(run(&["busy-a", "busy-b"]).success());
    assert!(!run(&["busy-a", "empty-b"]).success());
    assert!(!run(&["empty-a", "busy-b"]).success());
    let mut command = Command::new("cargo");
    command.args(["test", "-p", "a", "--package=b", "--", "-p", "c"]);
    let singles = split_packages(&command).unwrap();
    let rendered: Vec<Vec<_>> = singles
        .iter()
        .map(|single| {
            single
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        })
        .collect();
    assert_eq!(
        rendered,
        [
            ["test", "-p", "a", "--", "-p", "c"],
            ["test", "-p", "b", "--", "-p", "c"]
        ]
    );
}

#[test]
fn run_step_records_lock_wait_sample_only_for_cargo_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&worktree).unwrap();
    let lease = resolve_cargo_target(
        &worktree,
        &tmp.path().join("c/cargo-target"),
        "fc-rec",
        TEST_WAIT,
        &None,
    )
    .unwrap();
    let state = tmp.path().join("state");
    let stderr = b"Blocking waiting for file lock on build directory\n   Compiling x\n";
    let mut timestamps = [20, 180].into_iter();
    let (elapsed, _) = observe_stderr(stderr.as_slice(), || timestamps.next().unwrap(), |_| {});
    let (events, waited) = elapsed.finish(200);
    assert_eq!(events, 1);
    assert!(waited >= 150);

    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = executable_test_support::write_script(
        &bin,
        "cargo",
        "#!/bin/sh\necho 'Blocking waiting for file lock on build directory' >&2\necho '   Compiling x' >&2\n",
    );
    let mut command = Command::new(&fake);
    let status = run_step_with_state(
        &mut command,
        fake.to_str().unwrap(),
        &lease,
        Some(&state),
        &mut Vec::new(),
    )
    .unwrap();
    assert!(status.success());
    let summary = cargo_pool::summarize_lock_waits(&state).unwrap();
    assert_eq!(summary.len(), 1);
    let row = summary.values().next().expect("one host row");
    assert_eq!((row.builds, row.blocking_events), (1, 1));

    let mut other = Command::new("true");
    run_step_with_state(&mut other, "true", &lease, Some(&state), &mut Vec::new()).unwrap();
    let after = cargo_pool::summarize_lock_waits(&state).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after.values().next().unwrap().builds, 1);
}
