//! Drive the deployed timer commands around a Keeper restart and its index refresh.
#![cfg(unix)]
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// A curl stand-in. `STATUS` lists the answers to successive refresh control requests (the last
/// repeats); `APPLY` answers the scoped request. A number is a curl exit code.
const CURL: &str = r#"#!/bin/sh
case "$*" in
  *'"refresh":"'*)
    verb=unexpected
    case "$*" in *'"refresh":"status"'*) verb=status ;; *'"refresh":"start"'*) verb=start ;; *'"refresh":"resume"'*) verb=resume ;; esac
    echo "$verb" >> "$LOG"
    count=0
    while read -r line; do
      case "$line" in status|start|resume) count=$((count + 1)) ;; esac
    done < "$LOG"
    set -- $STATUS
    while [ "$count" -gt 1 ] && [ "$#" -gt 1 ]; do shift; count=$((count - 1)); done
    answer=$1 ;;
  *'"apply":true'*)
    case "$*" in *'"scheduled":true'*) echo apply:scheduled >> "$LOG" ;; *) echo apply >> "$LOG" ;; esac
    answer=$APPLY ;;
  *'"watch":true'*) echo watch >> "$LOG"; answer=watch ;;
  *) echo other >> "$LOG"; exit 22 ;;
esac
pending='{"scan":"pending","phase":"refresh","reason":"merge_index_running","generation":4'
case "$answer" in
  denied) printf '{"error":"forbidden","msg":"no"}\n403' ;;
  [0-9]*) exit "$answer" ;;
  running) printf '{"scan":"running","generation":3}\n200' ;;
  bare) printf '{"scan":"running"}\n200' ;;
  old) printf '{"scan":"idle"}\n200' ;;
  pending) printf '%s,"apply_started":false}\n200' "$pending" ;;
  started) printf '%s,"apply_started":true}\n200' "$pending" ;;
  watch) printf '{"merged_not_done":0,"alert":false,"would_close":[],"listed":[]}\n200' ;;
  *) printf '{"scan":"%s","generation":2,"merged_not_done":0}\n200' "$answer" ;;
esac
"#;

/// A systemctl stand-in that names one invocation per read from `IDS` (the last repeats).
const SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "$SHOWN"
count=0
while read -r line; do count=$((count + 1)); done < "$SHOWN"
set -- $IDS
while [ "$count" -gt 1 ] && [ "$#" -gt 1 ]; do shift; count=$((count - 1)); done
[ "$1" = none ] && exit 1
[ "$1" = stalled ] && exec /bin/sleep 60
printf 'LoadState=loaded\nActiveState=active\nInvocationID=%s\n' "$1"
"#;

const FIRST: &str = "11111111111111111111111111111111";
const SECOND: &str = "22222222222222222222222222222222";
const ZERO: &str = "00000000000000000000000000000000";

/// One timer run: its output, the requests it sent and the reads of the service manager.
struct Run {
    output: Output,
    requests: String,
    shown: String,
}

impl Run {
    fn code(&self) -> Option<i32> {
        self.output.status.code()
    }

    fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.output.stdout).into_owned()
    }

    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.output.stderr).into_owned()
    }
}

/// The arguments the deployed unit starts the binary with; `%S` is the unit's state directory.
fn deployed(unit: &str, state: &Path) -> Vec<String> {
    let line = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart=%h/.local/bin/plangraph "))
        .unwrap();
    line.split_whitespace()
        .map(|word| word.replace("%S", state.to_str().unwrap()))
        .collect()
}

fn close_args() -> Vec<String> {
    deployed(
        include_str!("../../../deploy/systemd/pg-merge-close.service"),
        Path::new("/unused"),
    )
}

fn run(root: &Path, arguments: &[String], status: &str, apply: &str, ids: &str, wait: &str) -> Run {
    let token = root.join("token");
    let (log, shown) = (root.join("requests"), root.join("shown"));
    fs::write(&token, "fixture").unwrap();
    fs::write(&log, "").unwrap();
    fs::write(&shown, "").unwrap();
    pg_worker_core::executable_test_support::write_executable(root.join("curl"), CURL);
    pg_worker_core::executable_test_support::write_executable(root.join("systemctl"), SYSTEMCTL);
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(arguments)
        .env_clear()
        .env("HOME", root)
        .env("PATH", root)
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", &token)
        .env("PG_MERGE_CLOSE_REFRESH_WAIT_SECS", wait)
        .env("LOG", &log)
        .env("SHOWN", &shown)
        .env("IDS", ids)
        .env("STATUS", status)
        .env("APPLY", apply)
        .output()
        .unwrap();
    let requests = fs::read_to_string(&log).unwrap();
    Run {
        output,
        requests: requests.split_whitespace().collect::<Vec<_>>().join(" "),
        shown: fs::read_to_string(&shown).unwrap(),
    }
}

/// A refresh or a confirmed restart takes the tick with exit zero; the next tick closes.
#[test]
fn deployed_timers_defer_a_confirmed_restart_then_resume() {
    let root = tempfile::tempdir().unwrap();
    let close = close_args();
    let restarted = format!("{FIRST} {SECOND}");
    for (status, apply, ids, requests) in [
        ("running", "ready", FIRST, "status"),
        ("7", "ready", restarted.as_str(), "status"),
        ("idle", "pending", FIRST, "status apply:scheduled"),
    ] {
        let tick = run(root.path(), &close, status, apply, ids, "0");
        assert_eq!(tick.code(), Some(0), "{status}: {:?}", tick.output);
        assert_eq!(
            tick.stdout(),
            "refresh_pending\t0\tdisposition=skipped-refresh\n",
            "{status} {apply}"
        );
        assert_eq!(tick.requests, requests, "{status}");
    }
    let tick = run(root.path(), &close, "7", "ready", &restarted, "0");
    let show = tick.shown.lines().next().unwrap();
    assert!(show.starts_with("--user show -p LoadState,"), "{show}");
    assert!(show.contains(",InvocationID,"), "{show}");
    assert!(show.ends_with(" -- plangraph-keeper.service"), "{show}");

    // The replacement Keeper is idle: the same invocation goes on and closes.
    let began = std::time::Instant::now();
    let tick = run(
        root.path(),
        &close,
        "7 running 7 idle",
        "ready",
        FIRST,
        "30",
    );
    assert_eq!(tick.code(), Some(0), "{:?}", tick.output);
    assert!(began.elapsed() >= std::time::Duration::from_secs(1));
    assert_eq!(tick.requests, "status status status status apply:scheduled");
    assert!(tick.stdout().contains("merged-not-done\t0"));
    // A status read that times out is read again.
    let tick = run(root.path(), &close, "28 idle", "ready", FIRST, "30");
    assert_eq!(tick.requests, "status status apply:scheduled");
    // A Keeper that was not restarted since the upgrade knows no scheduled marker.
    let tick = run(root.path(), &close, "old", "ready", FIRST, "0");
    assert_eq!(
        (tick.code(), tick.requests.as_str()),
        (Some(0), "status apply")
    );

    let state = root.path().join("watch");
    let proposal = state.join("pg-reconcile-merged/watch.json");
    fs::create_dir_all(proposal.parent().unwrap()).unwrap();
    fs::write(&proposal, "last proposal").unwrap();
    let reconcile = deployed(
        include_str!("../../../deploy/systemd/pg-reconcile-merged.service"),
        &state,
    );
    for (status, ids, requests) in [
        ("7", restarted.as_str(), "start"),
        ("running", FIRST, "start status"),
        ("running 28", FIRST, "start status"),
        ("bare", restarted.as_str(), "start status"),
    ] {
        let tick = run(root.path(), &reconcile, status, "ready", ids, "0");
        assert_eq!(tick.code(), Some(0), "{status}: {:?}", tick.output);
        assert_eq!(
            tick.stdout(),
            "refresh_pending\t0\tdisposition=skipped-refresh\n"
        );
        assert_eq!(tick.requests, requests, "{status}");
        assert_eq!(fs::read_to_string(&proposal).unwrap(), "last proposal");
    }
    let tick = run(
        root.path(),
        &reconcile,
        "7 idle idle ready",
        "ready",
        FIRST,
        "30",
    );
    assert_eq!(tick.code(), Some(0), "{:?}", tick.output);
    assert_eq!(tick.requests, "start start status resume watch");
    assert_ne!(fs::read_to_string(&proposal).unwrap(), "last proposal");
}

/// Without a sign of a restart, and for every answer that is a real failure, the unit fails.
#[test]
fn deployed_timers_keep_real_failures_visible() {
    let root = tempfile::tempdir().unwrap();
    let close = close_args();
    let same = FIRST;
    let zero = format!("{FIRST} {ZERO}");
    let unread = format!("none {SECOND}");
    for (status, apply, ids, requests, reason) in [
        ("7", "ready", same, "status", "curl_exit=7"),
        ("7", "ready", zero.as_str(), "status", "curl_exit=7"),
        ("7", "ready", unread.as_str(), "status", "curl_exit=7"),
        ("denied", "ready", same, "status", "http=403"),
        (
            "broken",
            "ready",
            same,
            "status",
            "no valid merge index status",
        ),
        (
            "bare",
            "ready",
            same,
            "status",
            "no valid merge index status",
        ),
        (
            "failed",
            "ready",
            same,
            "status",
            "merge index refresh failed",
        ),
        (
            "idle",
            "failed",
            same,
            "status apply:scheduled",
            "merge index refresh failed",
        ),
        (
            "idle",
            "started",
            same,
            "status apply:scheduled",
            "no valid merge index status",
        ),
        (
            "old",
            "pending",
            same,
            "status apply",
            "no valid merge index status",
        ),
        ("idle", "28", same, "status apply:scheduled", "curl_exit=28"),
    ] {
        let tick = run(root.path(), &close, status, apply, ids, "0");
        assert_eq!(tick.code(), Some(1), "{status} {apply}: {:?}", tick.output);
        assert_eq!(tick.requests, requests, "{status} {apply}");
        assert!(tick.stderr().contains(reason), "{}", tick.stderr());
    }

    let state = root.path().join("watch");
    let proposal = state.join("pg-reconcile-merged/watch.json");
    fs::create_dir_all(proposal.parent().unwrap()).unwrap();
    fs::write(&proposal, "last proposal").unwrap();
    let reconcile = deployed(
        include_str!("../../../deploy/systemd/pg-reconcile-merged.service"),
        &state,
    );
    for (status, reason) in [
        ("7", "curl_exit=7"),
        ("denied", "http=403"),
        ("failed", "merge index refresh failed"),
        ("bare", "no valid merge index status"),
    ] {
        let tick = run(root.path(), &reconcile, status, "ready", same, "0");
        assert_eq!(tick.code(), Some(1), "{status}: {:?}", tick.output);
        assert!(tick.stderr().contains(reason), "{}", tick.stderr());
        assert_eq!(fs::read_to_string(&proposal).unwrap(), "last proposal");
    }

    // A running reply without a generation explains no lost connection and no timeout.
    for (status, reason) in [("bare 7", "curl_exit=7"), ("bare 28", "curl_exit=28")] {
        let tick = run(root.path(), &reconcile, status, "ready", same, "0");
        assert_eq!(tick.code(), Some(1), "{status}: {:?}", tick.output);
        assert_eq!(tick.requests, "start status", "{status}");
        assert!(tick.stderr().contains(reason), "{}", tick.stderr());
        assert_eq!(fs::read_to_string(&proposal).unwrap(), "last proposal");
    }

    // A command that somebody runs does not wait out a restart.
    let restarted = format!("{FIRST} {SECOND}");
    for flag in ["--count", "--deploy-status"] {
        let one_off = ["merge-close".to_owned(), flag.to_owned()];
        let tick = run(root.path(), &one_off, "7 ready", "ready", &restarted, "0");
        assert_eq!(tick.code(), Some(1), "{flag}: {:?}", tick.output);
        assert_eq!(tick.requests, "start", "{flag}");
        assert!(tick.stderr().contains("curl_exit=7"), "{}", tick.stderr());
    }

    // A stalled user manager attests nothing and does not hold the job.
    let began = std::time::Instant::now();
    let tick = run(root.path(), &close, "7", "ready", "stalled", "0");
    assert_eq!(tick.code(), Some(1), "{:?}", tick.output);
    assert!(began.elapsed() < std::time::Duration::from_secs(30));
}
