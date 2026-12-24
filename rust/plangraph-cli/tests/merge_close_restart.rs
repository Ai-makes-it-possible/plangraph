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
  *'"refresh":"start"'*) printf '{"scan":"running","generation":3}\n200' ;;
  *'"refresh":"status"'*)
    if [ -f "$RESUMED" ]; then
      printf '{"scan":"ready"}\n200'
    else
      printf '{"scan":"idle"}\n200'
    fi ;;
  *'"refresh":"resume"'*) : > "$RESUMED"; printf '{"scan":"running","generation":1}\n200' ;;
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

/// The unit's stderr, which systemd journals, preserves a failed or invalid refresh reply.
#[cfg(unix)]
#[test]
fn scheduled_unit_reports_refresh_failure_details() {
    use std::{fs, process::Command};

    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    fs::write(&token, "fixture").unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
case "$*" in
  *'"refresh":"start"'*) printf '{"scan":"running"}\n200' ;;
  *'"refresh":"status"'*) printf '{"scan":"%s","reason":"forge deadline elapsed","step":"merged_pr_for","key":"demo:A","seconds":181}\n200' "$SCAN" ;;
  *) exit 22 ;;
esac
"#,
    );
    for (scan, prefix) in [
        ("failed", "keeper merge index refresh failed"),
        ("unexpected", "keeper reply has no valid merge index status"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["merge-close", "--scheduled", "--state"])
            .arg(root.path().join("state"))
            .env_clear()
            .env("HOME", root.path())
            .env("PATH", root.path())
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", &token)
            .env("SCAN", scan)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.starts_with(&format!("merge-close: {prefix}")),
            "{stderr}"
        );
        for detail in ["forge deadline elapsed", "merged_pr_for", "demo:A", "181"] {
            assert!(stderr.contains(detail), "{stderr}");
        }
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
    }
}

/// A continuation acquires the previous writer's lock before reading its freshly saved streak.
#[cfg(unix)]
#[test]
fn continuation_waits_for_the_state_writer_then_resumes() {
    use std::{
        fs,
        io::{BufRead, BufReader},
        process::{Command, Stdio},
        time::{SystemTime, UNIX_EPOCH},
    };

    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("pending.json");
    let token = root.path().join("token");
    fs::write(&token, "fixture").unwrap();
    let held = pg_worker_core::lockfile::try_lock(
        &plangraph_cli::merge_close_unit::lock_path(&state).unwrap(),
    )
    .unwrap()
    .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.path().join("curl"),
        r#"#!/bin/sh
case "$*" in
  *'"refresh":"resume"'*) printf '{"scan":"running"}\n200' ;;
  *'"refresh":"status"'*) printf '{"scan":"ready"}\n200' ;;
  *'"apply":true'*) printf '{"closed":[{"key":"demo:A"}],"merged_not_done":0}\n200' ;;
  *) exit 22 ;;
esac
"#,
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["merge-close", "--scheduled", "--state"])
        .arg(&state)
        .args(["--continue", "--project", "demo"])
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", root.path())
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", &token)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut waiting = String::new();
    stdout.read_line(&mut waiting).unwrap();
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fs::write(&state, format!(r#"{{"pending":1,"at":{at}}}"#)).unwrap();
    drop(held);
    let lines = stdout.lines().collect::<Result<Vec<_>, _>>().unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(waiting.starts_with("merge_close_waiting\t"), "{waiting}");
    assert!(output.status.success(), "{output:?}");
    assert!(lines.contains(&"closed\tdemo:A\t".to_owned()), "{lines:?}");
    assert_eq!(
        plangraph_cli::merge_close_unit::read_streak(&state).pending,
        0
    );
}
