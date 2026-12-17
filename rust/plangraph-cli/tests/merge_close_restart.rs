//! Scheduled entry points when the Keeper restarts during a refresh.

/// A replacement keeper starts idle while the timers are waiting on the old keeper's scan.
#[cfg(unix)]
#[test]
fn timers_retry_when_keeper_restarts_during_refresh() {
    use std::{fs, process::Command};

    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    fs::write(&token, "fixture").unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
case "$*" in
  *'"refresh":"start"'*) printf '{"scan":"running"}\n200' ;;
  *'"refresh":"status"'*) printf '{"scan":"idle"}\n200' ;;
  *'"refresh":"resume"'*) printf '{"scan":"ready"}\n200' ;;
  *'"refresh":"projects"'*) printf '{"projects":[]}\n200' ;;
  *'"watch":true'*) printf '{"merged_not_done":0,"alert":false,"would_close":[],"listed":[]}\n200' ;;
  *) exit 22 ;;
esac
"#,
    );
    for (arguments, state) in [
        (["merge-close", "--scheduled", "--state"], "pending.json"),
        (["reconcile-merged", "--dry-run", "--state"], "watch.json"),
    ] {
        let run = |wait, state| {
            Command::new(env!("CARGO_BIN_EXE_plangraph"))
                .args(arguments)
                .arg(root.path().join(state))
                .env_clear()
                .env("HOME", root.path())
                .env("PATH", root.path())
                .env("PG_URL", "http://127.0.0.1")
                .env("PG_TOKEN_FILE", &token)
                .env("PG_MERGE_CLOSE_REFRESH_WAIT_SECS", wait)
                .output()
                .unwrap()
        };
        let output = run("0", state);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("refresh_pending\t0"));

        let output = run("2", "resumed.json");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("refresh_pending"));
    }
}
