use super::run;
use std::{
    io::ErrorKind,
    process::Command,
    time::{Duration, Instant},
};

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

const SECOND: Duration = Duration::from_secs(1);
const FAR: Duration = Duration::from_secs(120);

/// A build that keeps printing is not cut off when it runs longer than the idle limit.
#[test]
fn a_build_that_keeps_printing_runs_past_the_idle_limit() {
    let mut command = shell("for i in 1 2 3 4 5 6 7 8 9 10; do echo step $i; sleep 0.4; done");
    let output = run(&mut command, SECOND, FAR).unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("step 10"));
}

/// A build that prints nothing but keeps a processor busy is still making progress.
#[cfg(target_os = "linux")]
#[test]
fn a_silent_build_that_computes_is_not_cut_off() {
    let mut command =
        shell("end=$(( $(date +%s) + 4 )); while [ $(date +%s) -lt $end ]; do :; done; echo done");
    let output = run(&mut command, SECOND, FAR).unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("done"));
}

/// A build that stands still is stopped after the idle limit, far before the hard end.
#[test]
fn a_build_that_stands_still_is_stopped_at_the_idle_limit() {
    let started = Instant::now();
    let error = run(&mut shell("sleep 60"), SECOND, FAR).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(error.to_string().contains("command timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// A build that never ends is stopped at the hard limit, even while it prints.
#[test]
fn a_build_that_prints_for_ever_is_stopped_at_the_hard_limit() {
    let started = Instant::now();
    let mut command = shell("while true; do echo busy; sleep 0.2; done");
    let error = run(&mut command, FAR, Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(error.to_string().contains("build limit"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// The exit status and both streams come back as they were written.
#[test]
fn a_failed_build_returns_its_status_and_both_streams() {
    let output = run(&mut shell("echo out; echo err >&2; exit 3"), SECOND, FAR).unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"out\n");
    assert_eq!(output.stderr, b"err\n");
}
