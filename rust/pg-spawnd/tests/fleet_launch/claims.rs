//! The fleet launch keeps its item claims while its writer may still be running.

use super::sandbox::{Launcher, Sandbox};
use pg_worker_core::{executable_test_support::write_ready_script, git_test_support};
use serde_json::json;
use std::{fs, process::Stdio};

const KEEPER: &str = r#"#!/bin/sh
test -n "$FIXTURE_ROOT" || exit 0
cat >/dev/null
for last do :; done
printf '%s\n' "$last" >> "$FIXTURE_ROOT/calls"
case "$last" in
  */v1/claim*) printf '{"epoch":4}' ;;
  */v1/whoami*) printf '{"name":"fixture-holder","role":"%s"}' "${FIXTURE_LEASE_ROLE:-l1}" ;;
  */v1/show) printf '{"state":"open","work_exists":{"lanes":[]}}' ;;
  *) printf '{}' ;;
esac
"#;

/// Set up one batch writer launch under a configured Keeper login.
fn prepare(launcher: &Launcher, spawner: bool) -> (Sandbox, std::process::Command) {
    let s = Sandbox::new(launcher);
    let git = |args: &[&str]| {
        let out = git_test_support::command(&s.path("work"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "fixture"]);
    let prompt = include_str!("../fixtures/batch-writer-input.txt").replace(
        "1111111111111111111111111111111111111111",
        &git(&["rev-parse", "HEAD"]),
    );
    fs::write(s.path("prompt"), prompt).unwrap();
    write_ready_script(&s.path("bin"), "curl", KEEPER);
    fs::write(s.path("token"), "fixture-token").unwrap();
    let mut command = s.launch("writer");
    command
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", s.path("token"));
    if spawner {
        command.env("FIXTURE_LEASE_ROLE", "spawner");
        write_ready_script(
            &s.path("bin"),
            "plangraph",
            r#"#!/bin/sh
test "$1 $2 $3" = 'keeper-policy client --' || exit 95
test -n "$PG_CLAIM_RUN_ID" || exit 96
printf '%s %s\n' "$4" "$PG_CLAIM_RUN_ID" >> "$FIXTURE_ROOT/run-lease-calls"
printf '/v1/%s\n' "$4" >> "$FIXTURE_ROOT/calls"
case "$4" in
  claim)
    test -z "$FIXTURE_CLAIM_ERROR" || { printf '%s\n' "$FIXTURE_CLAIM_ERROR" >&2; exit 2; }
    printf '{"epoch":4,"run_id":"%s"}' "$PG_CLAIM_RUN_ID" ;;
  release) test "$PG_EPOCH" = 4 || exit 97; printf '{"key":"%s"}' "$6" ;;
  *) exit 98 ;;
esac
"#,
        );
    }
    (s, command)
}

/// Launch one batch writer under a configured Keeper login, after `arrange` shaped the fake
/// host, and return whether the launch claimed and whether it released.
fn launch(
    launcher: &Launcher,
    exit_code: i32,
    spawner: bool,
    arrange: impl FnOnce(&Sandbox, &mut std::process::Command),
) -> (bool, bool) {
    let (s, mut command) = prepare(launcher, spawner);
    arrange(&s, &mut command);
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(exit_code), "{out:?}");
    if spawner {
        let run = fs::read_dir(s.path("xdg/plangraph/runs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name();
        let run = run.to_str().unwrap();
        let record = s.json(&format!("xdg/plangraph/runs/{run}/record.json"));
        assert_eq!(record["run_id"], run);
        let calls = fs::read_to_string(s.path("run-lease-calls")).unwrap();
        assert_eq!(calls, format!("claim {run}\nrelease {run}\n"));
    }
    let calls = fs::read_to_string(s.path("calls")).unwrap_or_default();
    (calls.contains("/v1/claim"), calls.contains("/v1/release"))
}

/// A background job whose session never resolves.
fn unresolved_job(s: &Sandbox) {
    fs::write(s.path("child.stdout"), "backgrounded 12345678\n").unwrap();
    s.write_json(
        "agents.json",
        json!([{"id":"12345678","kind":"background","name":"writer-0001",
                "cwd":s.path("work"),"state":"working"}]),
    );
}

/// A spawner login whose claim Keeper refuses as not claimable never starts its writer.
fn refused_claim_starts_no_writer(launcher: &Launcher) {
    let (s, mut command) = prepare(launcher, true);
    command.env("FIXTURE_CLAIM_ERROR", "bad_state: item is in review");
    let out = command.output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("keeper_claim_unknown"), "{stderr}");
    let calls = fs::read_to_string(s.path("run-lease-calls")).unwrap_or_default();
    assert_eq!(
        calls.lines().count(),
        1,
        "one refused claim, no release: {calls}"
    );
}

pub fn check(launcher: &Launcher) {
    refused_claim_starts_no_writer(launcher);
    let stopped = launch(launcher, 2, true, |s, _| unresolved_job(s));
    assert_eq!(stopped, (true, true), "a stopped job gives its claim back");
    let unacknowledged = launch(launcher, 2, false, |s, _| {
        unresolved_job(s);
        fs::write(s.path("stop.rc"), "1").unwrap();
    });
    assert_eq!(unacknowledged, (true, false), "the job may still run");
    let unnamed = launch(launcher, 2, false, |s, _| {
        fs::write(s.path("child.stdout"), "backgrounded no-id\n").unwrap();
        fs::write(s.path("agents.json"), "unfinished JSON").unwrap();
    });
    assert_eq!(unnamed, (true, false), "no job was named, so none stopped");
    // The launcher's own output fails after the session started: at its end when the output
    // is buffered, at once when it is not.
    for unbuffered in [false, true] {
        let unprinted = launch(launcher, 1, false, |_, command| {
            let full = fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap();
            command.stdout(Stdio::from(full));
            if unbuffered {
                command.env("PYTHONUNBUFFERED", "1");
            }
        });
        assert_eq!(
            unprinted,
            (true, false),
            "the session is running, unbuffered: {unbuffered}"
        );
    }
    println!("fleet-launch fixture claims::check passed");
}
