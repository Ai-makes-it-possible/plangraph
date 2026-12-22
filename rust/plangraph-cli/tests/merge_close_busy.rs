//! A busy keeper or a running refresh skips a scheduled pass; the third skip in a row fails.
#![cfg(unix)]

use std::{fs, process::Command, process::Output};

/// Run one command against a fake keeper whose answer the `mode` file chooses.
fn run(root: &std::path::Path, mode: &str, args: &[&str]) -> Output {
    fs::write(root.join("mode"), mode).unwrap();
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(args)
        .env_clear()
        .env("HOME", root)
        .env("PATH", root)
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", root.join("token"))
        .env("STATE_DIRECTORY", root.join("state"))
        .env("PG_MERGE_CLOSE_BUSY_WAIT_SECS", "0")
        .env("PG_MERGE_CLOSE_REFRESH_WAIT_SECS", "0")
        .env("MODE", root.join("mode"))
        .output()
        .unwrap()
}

/// A fake `curl` covering the running, ready, timed-out and broken keeper.
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("token"), "fixture").unwrap();
    fs::create_dir(root.path().join("state")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
/bin/cat >/dev/null
case "$(/bin/cat "$MODE")" in
  running) printf '{"scan":"running"}\n200' ;;
  timeout) exit 28 ;;
  ready) printf '{"scan":"ready","closed":[],"merged_not_done":0}\n200' ;;
  once) printf 'ready' > "$MODE"; printf '{"scan":"running"}\n200' ;;
  *) printf '{"scan":"failed","error":"broken"}\n200' ;;
esac
"#,
    );
    root
}

#[test]
fn keeper_scope_skips_twice_then_fails_and_a_ready_pass_resets() {
    let root = fixture();
    let args = ["merge-close", "--keeper-scope"];
    for count in 1..=2 {
        let output = run(root.path(), "running", &args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let line = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            line.starts_with(&format!("skip: refresh running count={count}/3")),
            "{line}"
        );
    }
    let third = run(root.path(), "timeout", &args);
    assert_eq!(third.status.code(), Some(1), "{third:?}");
    assert!(String::from_utf8_lossy(&third.stderr).contains("3 passes skipped in a row"));
    assert_eq!(run(root.path(), "ready", &args).status.code(), Some(0));
    let again = run(root.path(), "timeout", &args);
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    assert!(String::from_utf8_lossy(&again.stderr).starts_with("skip: keeper busy count=1/3"));
    assert_eq!(run(root.path(), "broken", &args).status.code(), Some(1));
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

#[test]
fn a_refresh_that_ends_within_the_wait_completes_the_close() {
    let root = fixture();
    let output = run(root.path(), "once", &["merge-close", "--keeper-scope"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("merged-not-done\t0"));
    assert!(output.stderr.is_empty(), "{output:?}");
}
