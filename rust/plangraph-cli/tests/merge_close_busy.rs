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
        .env("CONTROL", root.join("control"))
        .env("MODE", root.join("mode"));
    command
}

/// Run one command against a fake keeper: `control` answers the refresh requests, `mode` the
/// apply or proposal request that follows.
fn run(root: &std::path::Path, control: &str, mode: &str, args: &[&str]) -> Output {
    answers(root, control, mode);
    command(root).args(args).output().unwrap()
}

fn answers(root: &std::path::Path, control: &str, mode: &str) {
    fs::write(root.join("control"), control).unwrap();
    fs::write(root.join("mode"), mode).unwrap();
}

/// A fake `curl` covering the locked, occupied, running, ready, timed-out and broken keeper. Only
/// the apply and proposal requests are logged.
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("token"), "fixture").unwrap();
    fs::create_dir(root.path().join("state")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
/bin/cat >/dev/null
case "$*" in
  *'"refresh":"'*)
    case "$(/bin/cat "$CONTROL")" in
      timeout) exit 28 ;;
      running) printf '{"scan":"running","generation":3}\n200' ;;
      *) printf '{"scan":"ready","generation":2}\n200' ;;
    esac
    exit 0 ;;
  *'"apply":true'*) ready='{"scan":"ready","closed":[],"merged_not_done":0}\n200' ;;
  *'"apply":false'*) ready='{"scan":"ready","would_close":[{"key":"p:A"}]}\n200' ;;
  *'"watch":true'*) ready='{"merged_not_done":0,"alert":false,"would_close":[],"listed":[]}\n200' ;;
  *) exit 22 ;;
esac
printf 'call\n' >> "$MODE.calls"
locked='{"scan":"failed","within_budget":false,"reason":"merge close pass already running"}\n200'
case "$(/bin/cat "$MODE")" in
  locked) printf "$locked" ;;
  running) printf '{"scan":"running","generation":3}\n200' ;;
  timeout) exit 28 ;;
  occupied) printf '{"error":"merge_index_running"}\n409' ;;
  ready) printf "$ready" ;;
  once) printf 'ready' > "$MODE"; printf "$locked" ;;
  partial) printf '{"scan":"ready","would_close":[{"key":"p:A","deployment":{"duties":[{"host":"h","unit":"u.service"}]}}],"scan_errors":{"peer":"merge_index_tip_changed"},"merged_not_done":1}\n200' ;;
  quoted) printf '{"scan":"failed","reason":"git failed: merge_index_running"}\n200' ;;
  *) printf '{"scan":"failed","error":"broken"}\n200' ;;
esac
"#,
    );
    root
}

/// Count the apply and proposal requests made since the last call of this function.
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
        let output = run(root.path(), "ready", "locked", &args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(requests(root.path()), 2);
        let line = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            line.starts_with(&format!("skip: refresh running count={count}/3")),
            "{line}"
        );
    }
    let third = run(root.path(), "ready", "locked", &args);
    assert_eq!(third.status.code(), Some(1), "{third:?}");
    assert!(String::from_utf8_lossy(&third.stderr).contains("3 passes skipped in a row"));
    // A refresh seen before or at the apply counts the same way, and a pass starts the count over.
    for (control, mode, applies) in [("ready", "running", 2), ("running", "ready", 0)] {
        let ready = run(root.path(), "ready", "ready", &args);
        assert_eq!(ready.status.code(), Some(0), "{ready:?}");
        requests(root.path());
        let again = run(root.path(), control, mode, &args);
        assert_eq!(again.status.code(), Some(0), "{again:?}");
        assert_eq!(requests(root.path()), applies, "{control} {mode}");
        assert!(
            String::from_utf8_lossy(&again.stderr).starts_with("skip: refresh running count=1/3"),
            "{again:?}"
        );
    }
}

/// A lost apply answer or a failure that only quotes a busy marker fails at once, without a retry.
#[test]
fn keeper_scope_never_skips_or_repeats_a_pass_that_may_have_applied() {
    let root = fixture();
    let args = ["merge-close", "--keeper-scope"];
    for mode in ["timeout", "quoted", "broken"] {
        let output = run(root.path(), "ready", mode, &args);
        assert_eq!(output.status.code(), Some(1), "{mode}: {output:?}");
        assert_eq!(requests(root.path()), 1, "{mode}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("skip: "));
    }
}

/// A hand run closed nothing when a refresh took the whole wait, so it does not report success.
#[test]
fn a_hand_run_of_the_scope_fails_on_a_refresh() {
    let root = fixture();
    answers(root.path(), "running", "ready");
    let output = command(root.path())
        .env_remove("STATE_DIRECTORY")
        .args(["merge-close", "--keeper-scope"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("refresh is still running"));
    assert_eq!(requests(root.path()), 0);
}

/// Only a timeout of the proposal request is a skip. A status request that times out without a
/// sign of a refresh or a restart is an outage.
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
    for (control, mode, count) in [("running", "ready", 1), ("ready", "timeout", 2)] {
        let output = run(root.path(), control, mode, &args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{control} {mode}: {output:?}"
        );
        let line = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(line.contains(&format!("count={count}/3")), "{line}");
        let outage = run(root.path(), "timeout", "ready", &args);
        assert_eq!(outage.status.code(), Some(1), "{outage:?}");
        let line = String::from_utf8_lossy(&outage.stderr).into_owned();
        assert!(
            line.contains("curl_exit=28") && !line.contains("skip"),
            "{line}"
        );
    }
    let third = run(root.path(), "running", "ready", &args);
    assert_eq!(third.status.code(), Some(1), "{third:?}");
}

/// Without a unit state directory no file beside `--state` is counted, written or removed.
#[test]
fn a_hand_run_keeps_its_state_path_and_fails_on_a_timeout() {
    let root = fixture();
    let state = root.path().join("state/skipped-passes");
    fs::write(&state, "last proposal").unwrap();
    for (control, mode, code) in [("running", "ready", 0), ("ready", "timeout", 1)] {
        answers(root.path(), control, mode);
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
    let args = ["merge-close", "--keeper-scope"];
    let output = run(root.path(), "ready", "once", &args);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("merged-not-done\t0"));
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// A list from a partial scan is no list to compare, and the duties of its closes are named.
#[test]
fn a_dry_run_with_a_scan_error_fails_and_names_the_duties() {
    let root = fixture();
    let args = ["merge-close", "--keeper-scope", "--dry-run"];
    let output = run(root.path(), "ready", "partial", &args);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "p:A\n");
    let said = String::from_utf8_lossy(&output.stderr);
    for line in [
        "scan-error\tpeer\tmerge_index_tip_changed\n",
        "duty\tp:A\th:u.service\n",
        "merged-not-live\t1\n",
        "the key list is incomplete",
    ] {
        assert!(said.contains(line), "{line}: {said}");
    }
}

/// A dry run neither counts a skip nor starts the count over.
#[test]
fn a_dry_run_leaves_the_skip_counter_alone() {
    let root = fixture();
    let counter = root.path().join("state/skipped-passes");
    fs::write(&counter, "1").unwrap();
    let args = ["merge-close", "--keeper-scope", "--dry-run"];
    for (mode, code) in [("ready", 0), ("locked", 1)] {
        let output = run(root.path(), "ready", mode, &args);
        assert_eq!(output.status.code(), Some(code), "{mode}: {output:?}");
        assert_eq!(fs::read_to_string(&counter).unwrap(), "1", "{mode}");
    }
}

/// Both commands hand the retry what is left of their pass: a pause the pass cannot hold is not
/// slept, and the refusal is counted as a skip.
#[test]
fn a_busy_keeper_is_not_retried_past_the_pass_budget() {
    let root = fixture();
    let state = root.path().join("state/watch.json");
    let state = state.to_str().unwrap();
    let close: &[&str] = &["merge-close", "--keeper-scope"];
    let reconcile: &[&str] = &["reconcile-merged", "--dry-run", "--state", state];
    answers(root.path(), "ready", "occupied");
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
