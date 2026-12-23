//! Drive the deployed close unit's command, `merge-close --keeper-scope`, around a Keeper refresh.
#![cfg(unix)]
use std::{
    fs,
    process::{Command, Output},
};

/// A curl stand-in. `STATUS` lists the answers to successive status requests (the last repeats);
/// `APPLY` answers the scoped request. A number is a curl exit code.
const CURL: &str = r#"#!/bin/sh
case "$*" in
  *'"refresh":"status"'*)
    echo status >> "$LOG"
    count=0
    while read -r line; do [ "$line" = status ] && count=$((count + 1)); done < "$LOG"
    set -- $STATUS
    while [ "$count" -gt 1 ] && [ "$#" -gt 1 ]; do shift; count=$((count - 1)); done
    answer=$1 ;;
  *'"apply":true'*) echo apply >> "$LOG"; answer=$APPLY ;;
  *) echo other >> "$LOG"; exit 22 ;;
esac
case "$answer" in
  denied) printf '{"error":"forbidden","msg":"no"}\n403' ;;
  [0-9]*) exit "$answer" ;;
  *) printf '{"scan":"%s","merged_not_done":0}\n200' "$answer" ;;
esac
"#;

/// Run the unit's command once; the second value is the sequence of requests sent.
fn close(status: &str, apply: &str, wait: &str) -> (Output, String) {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("token");
    let log = root.path().join("requests");
    fs::write(&token, "fixture").unwrap();
    fs::write(&log, "").unwrap();
    pg_worker_core::executable_test_support::write_executable(root.path().join("curl"), CURL);
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["merge-close", "--keeper-scope"])
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", root.path())
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", &token)
        .env("PG_MERGE_CLOSE_REFRESH_WAIT_SECS", wait)
        .env("LOG", &log)
        .env("STATUS", status)
        .env("APPLY", apply)
        .output()
        .unwrap();
    let requests = fs::read_to_string(&log).unwrap();
    (
        output,
        requests.split_whitespace().collect::<Vec<_>>().join(" "),
    )
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A refresh still running at the wait is a skipped tick, and nothing is applied.
#[test]
fn a_running_refresh_is_a_skipped_tick_with_exit_zero() {
    let (output, requests) = close("running", "ready", "0");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text(&output.stdout),
        "refresh_pending\t0\tdisposition=skipped-refresh\n"
    );
    assert_eq!(requests, "status");
}

/// A restart in the middle of the wait (connection refused, then an idle keeper) still applies once.
#[test]
fn the_wait_retries_with_a_pause_and_applies_once_the_refresh_ends() {
    let began = std::time::Instant::now();
    let (output, requests) = close("7 running 7 ready", "ready", "30");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(began.elapsed() >= std::time::Duration::from_secs(1));
    assert_eq!(requests, "status status status status apply");
    assert!(
        text(&output.stdout).contains("merged-not-done\t0"),
        "{output:?}"
    );

    let (output, requests) = close("idle", "ready", "30");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(requests, "status apply");

    let (output, _) = close("running 7", "ready", "1");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        text(&output.stdout).starts_with("refresh_pending\t"),
        "{output:?}"
    );
}

/// No sign of a refresh, a refused request, a failed pass or a lost apply reply stay failures.
#[test]
fn real_errors_still_end_with_one() {
    for (status, apply, requests, reason) in [
        ("7", "ready", "status", "curl_exit=7"),
        ("denied", "ready", "status", "http=403"),
        ("broken", "ready", "status", "no valid merge index status"),
        (
            "idle",
            "failed",
            "status apply",
            "merge index refresh failed",
        ),
        (
            "failed",
            "failed",
            "status apply",
            "merge index refresh failed",
        ),
        ("idle", "28", "status apply", "curl_exit=28"),
    ] {
        let (output, sent) = close(status, apply, "0");
        assert_eq!(
            output.status.code(),
            Some(1),
            "{status} {apply}: {output:?}"
        );
        assert_eq!(sent, requests, "{status} {apply}");
        assert!(text(&output.stderr).contains(reason), "{output:?}");
    }
}
