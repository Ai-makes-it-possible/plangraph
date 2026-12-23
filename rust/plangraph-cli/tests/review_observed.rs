//! `plangraph review` puts an observed run of the changed tests into every seat prompt.

mod review_support;

#[cfg(unix)]
use pg_worker_core::executable_test_support::write_ready_executable;
#[cfg(unix)]
use review_support::{git, init_repo_with_origin, plangraph_bin, repo_root, write_mock_spawner};
#[cfg(unix)]
use std::{fs, path::Path, process::Command};

/// Review a head that changes one Python test, with `jail` as the value of `PG_JAIL_BIN`.
/// Returns the prompt the first seat received.
#[cfg(unix)]
fn seat_prompt(root: &Path, work: &Path, base: &str, jail: &Path) -> String {
    let head = git(work, &["rev-parse", "HEAD"]);
    let (state, log) = (root.join("state"), root.join("spawner.jsonl"));
    let mock = write_mock_spawner(root, &state, &log, "fenced_pass");
    let out = Command::new(plangraph_bin())
        .args(["review", "--repo"])
        .arg(work)
        .args(["--base", base, "--head", &head, "--no-fetch"])
        .args(["--item", "plangraph:REVIEW-CMD", "--state"])
        .arg(&state)
        .arg("--approval")
        .arg(root.join("approval.txt"))
        .env("PLANGRAPH_SPAWNER_CMD", &mock)
        .env("PYTHONPATH", repo_root().join("src"))
        .env("XDG_STATE_HOME", root.join("site-state"))
        .env("PG_JAIL_BIN", jail)
        .env("REVIEW_OBSERVED_SECRET", "must-not-reach-a-test")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let events = fs::read_to_string(log).unwrap();
    events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find_map(|event| event["prompt"].as_str().map(str::to_owned))
        .expect("a seat prompt")
}

/// A repository whose branch adds one Python test file.
#[cfg(unix)]
fn changed_test_repo() -> (tempfile::TempDir, std::path::PathBuf, String) {
    let (tmp, work, _bare, base) = init_repo_with_origin();
    git(&work, &["checkout", "-b", "feat"]);
    fs::create_dir_all(work.join("tests")).unwrap();
    fs::write(work.join("tests/test_new.py"), "def test_new(): pass\n").unwrap();
    git(&work, &["add", "tests/test_new.py"]);
    git(&work, &["commit", "-m", "c1\n\nWriter: gemini run-1"]);
    (tmp, work, base)
}

/// The changed test runs in the jail, without the caller's environment, and the seat reads
/// its summary line.
#[cfg(unix)]
#[test]
fn a_seat_reads_the_summary_line_of_the_changed_tests_run_in_the_jail() {
    let (tmp, work, base) = changed_test_repo();
    let (jail, calls) = (tmp.path().join("jail"), tmp.path().join("calls"));
    write_ready_executable(
        &jail,
        format!(
            "#!/bin/sh\n[ $# -eq 0 ] && exit 0\n\
             echo \"$* secret=${{REVIEW_OBSERVED_SECRET:-none}}\" >> {}\n\
             echo '1 passed in 0.01s'\n",
            calls.display()
        ),
    );

    let prompt = seat_prompt(tmp.path(), &work, &base, &jail);

    assert!(prompt.contains("OBSERVED TEST RUN"), "{prompt}");
    assert!(prompt.contains(": passed"), "{prompt}");
    assert!(prompt.contains("1 passed in 0.01s"), "{prompt}");
    let call = fs::read_to_string(calls).unwrap();
    assert!(call.contains("-m pytest"), "{call}");
    assert!(call.contains("tests/test_new.py"), "{call}");
    assert!(call.contains("secret=none"), "{call}");
}

/// Without a jail the head's tests are not run, and the seat is told so.
#[cfg(unix)]
#[test]
fn without_a_jail_nothing_runs_and_the_seat_is_told() {
    let (tmp, work, base) = changed_test_repo();

    let prompt = seat_prompt(tmp.path(), &work, &base, &tmp.path().join("no-jail"));

    assert!(prompt.contains("OBSERVED TEST RUN"), "{prompt}");
    assert!(prompt.contains(": unavailable"), "{prompt}");
    assert!(prompt.contains("no test was run"), "{prompt}");
}

/// The checkout for the run starts no hook: with a relative hook folder the hook would be a
/// file of the unreviewed head, started outside the jail.
#[cfg(unix)]
#[test]
fn the_checkout_of_the_run_starts_no_hook_of_the_head() {
    let (tmp, work, base) = changed_test_repo();
    let marker = tmp.path().join("hook-ran");
    fs::create_dir_all(work.join("hooks")).unwrap();
    let hook = work.join("hooks/post-checkout");
    let body = format!(
        "#!/bin/sh\n[ $# -eq 0 ] && exit 0\ntouch {}\n",
        marker.display()
    );
    write_ready_executable(&hook, body);
    git(&work, &["add", "hooks/post-checkout"]);
    git(&work, &["commit", "-m", "c2\n\nWriter: gemini run-2"]);
    git(&work, &["config", "core.hooksPath", "hooks"]);
    let jail = tmp.path().join("jail");
    write_ready_executable(&jail, "#!/bin/sh\necho '1 passed in 0.01s'\n");

    let prompt = seat_prompt(tmp.path(), &work, &base, &jail);

    assert!(prompt.contains(": passed"), "{prompt}");
    assert!(!marker.exists(), "a hook of the head ran outside the jail");
}
