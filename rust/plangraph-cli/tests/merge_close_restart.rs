//! Scheduled entry points during Keeper refreshes and transport failures.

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
  *'"refresh":"status"'*)
    if [ -f "$RESUMED" ]; then
      printf '{"scan":"ready"}\n200'
    else
      printf '{"scan":"idle"}\n200'
    fi ;;
  *'"refresh":"resume"'*) : > "$RESUMED"; printf '{"scan":"running"}\n200' ;;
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
        let state = root.path().join(state);
        let resumed = state.with_extension("resumed");
        let reconcile = arguments[0] == "reconcile-merged";
        if reconcile {
            fs::write(&state, "last proposal").unwrap();
        }
        let run = |wait| {
            Command::new(env!("CARGO_BIN_EXE_plangraph"))
                .args(arguments)
                .arg(&state)
                .env_clear()
                .env("HOME", root.path())
                .env("PATH", root.path())
                .env("PG_URL", "http://127.0.0.1")
                .env("PG_TOKEN_FILE", &token)
                .env("RESUMED", &resumed)
                .env("PG_MERGE_CLOSE_REFRESH_WAIT_SECS", wait)
                .output()
                .unwrap()
        };
        let output = run("0");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("refresh_pending\t0"));
        assert!(!resumed.exists());
        if reconcile {
            assert_eq!(fs::read_to_string(&state).unwrap(), "last proposal");
        }

        let output = run("5");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(resumed.is_file());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("refresh_pending"));
    }
}

#[cfg(unix)]
/// Keeper transport and HTTP failures reach the journal with distinct causes.
#[test]
fn merge_close_reports_curl_exits_and_keeper_refusals() {
    use std::{fs, process::Command};

    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    fs::write(&token, "fixture").unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
case "$FIXTURE_FAILURE" in
    7|28) exit "$FIXTURE_FAILURE" ;;
    409) printf '{"error":"evidence_unverified","msg":"merge evidence unavailable"}\n409\napplication/json\n75' ;;
    running) printf '{"error":"merge_index_running","msg":"index scan in progress"}\n409' ;;
esac
"#,
    );
    for (failure, expected) in [
        ("7", "curl_exit=7"),
        ("28", "curl_exit=28"),
        (
            "409",
            "http=409 error=evidence_unverified msg=merge evidence unavailable",
        ),
        (
            "running",
            "http=409 error=merge_index_running msg=index scan in progress",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["merge-close", "--scheduled", "--state"])
            .arg(root.path().join("state"))
            .env_clear()
            .env("HOME", root.path())
            .env("PATH", root.path())
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", &token)
            .env("PG_MERGE_CLOSE_REFRESH_WAIT_SECS", "0")
            .env("FIXTURE_FAILURE", failure)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{stderr}");
    }
}
