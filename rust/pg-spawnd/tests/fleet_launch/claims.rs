//! The fleet launch keeps its item claims while its writer may still be running.

use super::sandbox::{Launcher, Sandbox};
use pg_worker_core::{executable_test_support::write_ready_script, git_test_support};
use serde_json::json;
use std::{fs, process::Stdio};

const KEEPER: &str = r#"#!/bin/sh
test -n "$FIXTURE_ROOT" || exit 0
cat >/dev/null
for last do
    case "$last" in '{'*) body=$last;; esac
done
printf '%s\n' "$last" >> "$FIXTURE_ROOT/calls"
case "$last" in
  */v1/claim*)
    printf '%s\n' "$body" > "$FIXTURE_ROOT/claim.json"
    if [ "$FIXTURE_FLEET_UNCLAIMABLE" = 1 ]; then
      printf '{"error":"bad_state","msg":"dependencies unfinished"}'
    else
      case "$body" in
        *run_id*) touch "$FIXTURE_ROOT/granted"; printf '{"epoch":4}';;
        *) printf '{"error":"forbidden","msg":"spawner lease requests require a valid run_id"}';;
      esac
    fi ;;

  */v1/release*) printf '%s\n' "$body" > "$FIXTURE_ROOT/release.json"; printf '{}' ;;
  */v1/show) printf '{"state":"open","work_exists":{"lanes":[]}}' ;;
  *) printf '{}' ;;
esac
"#;

/// Launch one batch writer under a configured Keeper login, after `arrange` shaped the fake
/// host, and return whether the launch claimed and whether it released.
fn launch(
    launcher: &Launcher,
    exit_code: i32,
    arrange: impl FnOnce(&Sandbox, &mut std::process::Command),
) -> (bool, bool) {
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
    arrange(&s, &mut command);
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(exit_code), "{out:?}");
    let calls = fs::read_to_string(s.path("calls")).unwrap_or_default();
    if s.path("claim.json").exists() {
        let claim = s.json("claim.json");
        assert!(claim["run_id"]
            .as_str()
            .is_some_and(pg_worker_core::run::record::valid_run_id));
        if s.path("release.json").exists() {
            let release = s.json("release.json");
            assert_eq!(release["run_id"], claim["run_id"]);
            assert_eq!(release["key"], claim["key"]);
            assert_eq!(release["epoch"], 4);
        }
        if exit_code == 0 {
            let spec = s.json("state/launch/sessions/writer-0001.json");
            assert_eq!(spec["run_id"], claim["run_id"]);
            let record = s.json(&format!(
                "xdg/plangraph/runs/{}/record.json",
                claim["run_id"].as_str().unwrap()
            ));
            assert_eq!(record["run_id"], claim["run_id"]);
            if s.path("granted").exists() {
                assert_eq!(
                    record["keeper_owned_epochs"][claim["key"].as_str().unwrap()],
                    4
                );
            } else {
                assert!(record["keeper_owned_epochs"].is_null());
            }
        }
    }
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

pub fn check(launcher: &Launcher) {
    let started = launch(launcher, 0, |_, _| {});
    assert_eq!(started, (true, false), "the started job keeps its claim");
    let unclaimable = launch(launcher, 0, |_, command| {
        command.env("FIXTURE_FLEET_UNCLAIMABLE", "1");
    });
    assert_eq!(
        unclaimable,
        (true, false),
        "the fleet start tolerates an ordinary claim refusal"
    );
    let stopped = launch(launcher, 2, |s, _| unresolved_job(s));
    assert_eq!(stopped, (true, true), "a stopped job gives its claim back");
    let unacknowledged = launch(launcher, 2, |s, _| {
        unresolved_job(s);
        fs::write(s.path("stop.rc"), "1").unwrap();
    });
    assert_eq!(unacknowledged, (true, false), "the job may still run");
    let unnamed = launch(launcher, 2, |s, _| {
        fs::write(s.path("child.stdout"), "backgrounded no-id\n").unwrap();
        fs::write(s.path("agents.json"), "unfinished JSON").unwrap();
    });
    assert_eq!(unnamed, (true, false), "no job was named, so none stopped");
    // The launcher's own output fails after the session started: at its end when the output
    // is buffered, at once when it is not.
    for unbuffered in [false, true] {
        let unprinted = launch(launcher, 1, |_, command| {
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
