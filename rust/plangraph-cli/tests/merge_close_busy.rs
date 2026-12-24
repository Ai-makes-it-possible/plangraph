//! A running pass or refresh skips a scheduled run; the third skip in a row fails.
#![cfg(unix)]

use std::{
    fs,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

/// The binary as the scheduled unit starts it, against the fake keeper in `root`.
fn command(root: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .env_clear()
        .env("HOME", root)
        .env("PATH", root)
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", root.join("token"))
        .env("STATE_DIRECTORY", root.join("state"))
        .env("PG_MERGE_CLOSE_BUSY_WAIT_SECS", "0")
        .env("PG_MERGE_CLOSE_REFRESH_WAIT_SECS", "0")
        .env("MODE", root.join("mode"));
    command
}

/// Run one command against a fake keeper whose answer the `mode` file chooses.
fn run(root: &std::path::Path, mode: &str, args: &[&str]) -> Output {
    fs::write(root.join("mode"), mode).unwrap();
    command(root).args(args).output().unwrap()
}

/// A fake `curl` covering the locked, occupied, running, ready, pending, timed-out and broken keeper.
/// Refresh control requests are answered apart and only the other requests are counted.
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("token"), "fixture").unwrap();
    fs::create_dir(root.path().join("state")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
/bin/cat >/dev/null
mode="$(/bin/cat "$MODE")"
case "$*" in
  *'"refresh":"'*)
    case "$mode:$*" in
      running:*) printf '{"scan":"running","generation":1}\n200' ;;
      occupied:*) printf '{"scan":"ready","generation":1}\n200' ;;
      timeout:*'"refresh":"start"'*) exit 28 ;;
      *) printf '{"scan":"idle","generation":1}\n200' ;;
    esac
    exit 0 ;;
esac
printf 'call\n' >> "$MODE.calls"
locked='{"scan":"failed","within_budget":false,"reason":"merge close pass already running"}\n200'
case "$mode" in
  locked) printf "$locked" ;;
  pending) printf '{"scan":"pending","phase":"refresh","reason":"merge_index_running","generation":1,"apply_started":false}\n200' ;;
  timeout) exit 28 ;;
  occupied) printf '{"error":"merge_index_running"}\n409' ;;
  ready) printf '{"scan":"ready","closed":[],"merged_not_done":0}\n200' ;;
  once) printf 'ready' > "$MODE"; printf "$locked" ;;
  quoted) printf '{"scan":"failed","reason":"git failed: merge_index_running"}\n200' ;;
  *) printf '{"scan":"failed","error":"broken"}\n200' ;;
esac
"#,
    );
    root
}

/// Count the keeper requests made since the last call of this function.
fn requests(root: &std::path::Path) -> usize {
    let path = root.join("mode.calls");
    let count = fs::read_to_string(&path).map_or(0, |calls| calls.lines().count());
    let _ = fs::remove_file(path);
    count
}

/// The deployed scoped handler's lock refusal is retried once, counted and reset by a pass.
#[test]
fn keeper_scope_skips_twice_then_fails_and_a_ready_pass_resets() {
    let root = fixture();
    let args = ["merge-close", "--keeper-scope"];
    for count in 1..=2 {
        let output = run(root.path(), "locked", &args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(requests(root.path()), 2);
        let line = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            line.starts_with(&format!("skip: refresh running count={count}/3")),
            "{line}"
        );
    }
    let third = run(root.path(), "locked", &args);
    assert_eq!(third.status.code(), Some(1), "{third:?}");
    assert!(String::from_utf8_lossy(&third.stderr).contains("3 passes skipped in a row"));
    assert_eq!(run(root.path(), "ready", &args).status.code(), Some(0));
    let again = run(root.path(), "running", &args);
    assert!(String::from_utf8_lossy(&again.stderr).starts_with("skip: refresh running count=1/3"));
}

/// A refresh that began after the status request is answered as pending to the marked timer apply.
#[test]
fn a_marked_apply_the_keeper_did_not_start_is_a_counted_skip() {
    let root = fixture();
    let args = ["merge-close", "--keeper-scope", "--scheduled"];
    for code in [0, 0, 1] {
        let output = run(root.path(), "pending", &args);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert_eq!(requests(root.path()), 1);
        assert!(String::from_utf8_lossy(&output.stdout).contains("disposition=skipped-refresh"));
    }
}

/// A lost apply answer or a failure that only quotes a busy marker fails at once, without a retry.
#[test]
fn keeper_scope_never_skips_or_repeats_a_pass_that_may_have_applied() {
    let root = fixture();
    let args = ["merge-close", "--keeper-scope"];
    for mode in ["timeout", "quoted", "broken"] {
        let output = run(root.path(), mode, &args);
        assert_eq!(output.status.code(), Some(1), "{mode}: {output:?}");
        assert_eq!(requests(root.path()), 1, "{mode}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("skip: "));
    }
}

#[test]
fn reconcile_merged_counts_a_pending_refresh_and_a_timeout_as_skips() {
    let root = fixture();
    let state = root.path().join("state/watch.json");
    let args = [
        "reconcile-merged",
        "--dry-run",
        "--state",
        state.to_str().unwrap(),
    ];
    for mode in ["running", "timeout"] {
        let output = run(root.path(), mode, &args);
        assert_eq!(output.status.code(), Some(0), "{mode}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("skip: "));
    }
    let third = run(root.path(), "running", &args);
    assert_eq!(third.status.code(), Some(1), "{third:?}");
}

/// Without a unit state directory no file beside `--state` is counted, written or removed.
#[test]
fn a_hand_run_keeps_its_state_path_and_fails_on_a_timeout() {
    let root = fixture();
    let state = root.path().join("state/skipped-passes");
    fs::write(&state, "last proposal").unwrap();
    for (mode, code) in [("running", 0), ("timeout", 1)] {
        fs::write(root.path().join("mode"), mode).unwrap();
        let output = command(root.path())
            .env_remove("STATE_DIRECTORY")
            .args(["reconcile-merged", "--dry-run", "--state"])
            .arg(&state)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{mode}: {output:?}");
        assert_eq!(fs::read_to_string(&state).unwrap(), "last proposal");
    }
}

#[test]
fn a_pass_that_ends_within_the_wait_completes_the_close() {
    let root = fixture();
    let output = run(root.path(), "once", &["merge-close", "--keeper-scope"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("merged-not-done\t0"));
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// A retry the pass has no time left for is not slept for, and the refusal is counted as a skip.
#[test]
fn a_busy_keeper_is_not_retried_past_the_pass_budget() {
    let root = fixture();
    let state = root.path().join("state/watch.json");
    let state = state.to_str().unwrap();
    let close: &[&str] = &["merge-close", "--keeper-scope"];
    let reconcile: &[&str] = &["reconcile-merged", "--dry-run", "--state", state];
    fs::write(root.path().join("mode"), "occupied").unwrap();
    for args in [close, reconcile] {
        let mut child = command(root.path())
            .env("PG_MERGE_CLOSE_BUSY_WAIT_SECS", "600")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= end {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("{args:?} slept for a retry past the pass budget");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(requests(root.path()), 1, "{args:?}");
        let line = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(line.starts_with("skip: refresh running"), "{line}");
    }
}
