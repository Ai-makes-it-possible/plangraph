use super::*;
use pg_worker_core::executable_test_support::write_ready_executable;

fn policy(folder: &Path, body: &str) -> std::path::PathBuf {
    let path = folder.join("policy");
    write_ready_executable(
        &path,
        format!("#!/bin/sh\n[ $# -eq 0 ] && exit 0\n{body}\n"),
    );
    path
}

/// The step runs the prepared program with the warn-only flag on the pushed range.
#[test]
fn the_step_runs_the_prepared_program_on_the_pushed_range() {
    let folder = tempfile::tempdir().unwrap();
    let program = policy(folder.path(), "echo \"args: $*\"");
    let text = run(
        &program,
        folder.path(),
        "aaa",
        "bbb",
        Duration::from_secs(20),
    );
    assert_eq!(
        text,
        "args: --check-changelog-docs --base aaa --head bbb --warn-only\n"
    );
}

/// A step that only warns is never a refusal: the time limit and a failing run are text.
#[test]
fn a_time_limit_or_a_failed_run_of_the_step_is_a_line_of_text() {
    let folder = tempfile::tempdir().unwrap();
    let slow = policy(folder.path(), "sleep 30");
    let text = run(&slow, folder.path(), "a", "b", Duration::from_millis(300));
    assert!(
        text.contains("gave no result") && text.contains("push goes on"),
        "{text}"
    );
    let missing = folder.path().join("no-such-program");
    let text = run(&missing, folder.path(), "a", "b", Duration::from_secs(5));
    assert!(text.contains("gave no result"), "{text}");
    let failing = policy(folder.path(), "echo 'docs: missing'; exit 3");
    let text = run(&failing, folder.path(), "a", "b", Duration::from_secs(20));
    assert_eq!(text, "docs: missing\n");
}

/// Without a prepared policy nothing is built: the step says so and ends. A program named by the
/// caller's environment is not used.
#[test]
fn without_a_prepared_policy_the_step_starts_no_program() {
    let folder = tempfile::tempdir().unwrap();
    let marker = folder.path().join("started");
    let own = policy(folder.path(), &format!("touch {}", marker.display()));
    std::env::set_var("PG_POLICY_BIN", &own);
    let text = report(folder.path(), "a", "b", None, Duration::from_secs(5));
    std::env::remove_var("PG_POLICY_BIN");
    assert!(text.contains("skipped: no prepared policy"), "{text}");
    assert!(!marker.exists());
    let stale = folder.path().join("no-record");
    let text = report(
        folder.path(),
        "a",
        "b",
        Some(stale.as_os_str()),
        Duration::from_secs(5),
    );
    assert!(
        text.contains("skipped: missing or stale protected policy"),
        "{text}"
    );
    assert!(!marker.exists());
}
