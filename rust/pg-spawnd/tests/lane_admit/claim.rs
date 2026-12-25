use super::binary;
use serde_json::{json, Value};
use std::{fs, process::Command};

/// Run the real supervisor on an admitted request against a scripted Keeper, and return the
/// run record and the requests the Keeper got. The request names no repository, so a run that
/// gets past its claim fails before any writer turn.
fn supervise(claim_reply: &str) -> (Value, Vec<String>, bool) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let run = dir.join("state/runs/run-claimfixture");
    let mount = dir.join("mount");
    fs::create_dir_all(&run).unwrap();
    fs::create_dir(&mount).unwrap();
    let token = dir.join("token");
    fs::write(&token, "fixture-token").unwrap();
    let calls = dir.join("calls");
    pg_worker_core::executable_test_support::write_ready_script(
        dir,
        "curl",
        r#"#!/bin/sh
        test -n "$FIXTURE_CALLS" || exit 0
        printf '%s\n' "$*" >> "$FIXTURE_CALLS"
        for last do :; done
        case "$last" in
          */v1/claim*) printf '%s' "$FIXTURE_CLAIM" ;;
          */v1/show) printf '%s' '{"state":"claimed","epoch":9,"claimed_by":"fixture-other"}' ;;
          *) printf '{}' ;;
        esac
        "#,
    );
    let request = run.join("native-request.json");
    let input = json!({"record_path":run.join("record.json"), "prompt":"brief",
        "record":{"repo":dir, "run_id":"run-claimfixture", "tool_path":"/missing"},
        "card":{"lane_admitted":true, "item_keys":["demo:A"]}});
    fs::write(&request, input.to_string()).unwrap();
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&inherited));
    let output = Command::new(binary::spawnd())
        .arg("native-writer")
        .arg(&request)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("PLANGRAPH_BUILD_MOUNTS", &mount)
        .env("PG_TEST_BUILD_MOUNT", &mount)
        .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
        .env_remove(pg_worker_core::host_profile::WORKTREE_POLICY)
        .env_remove(pg_worker_core::host_profile::BUILD_POLICY)
        .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT")
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", &token)
        .env("FIXTURE_CALLS", &calls)
        .env("FIXTURE_CLAIM", claim_reply)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let record = serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
    let calls = fs::read_to_string(calls).unwrap_or_default();
    let kept = run.join("lane-claim.json").exists();
    (record, calls.lines().map(str::to_owned).collect(), kept)
}

#[test]
fn a_supervisor_whose_key_is_claimed_is_refused_before_its_writer_starts() {
    let (record, calls, kept) = supervise(r#"{"error":"conflict","msg":"demo:A already claimed"}"#);
    assert_eq!(record["status"], "refused", "{record}");
    let reason = record["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("lane_collision: demo:A is held by claim of fixture-other (epoch 9"),
        "{reason}"
    );
    assert!(record["session_id"].is_null() && !kept);
    assert!(!calls.iter().any(|call| call.contains("/v1/release")));
}

#[test]
fn a_launch_that_fails_after_its_claim_releases_it() {
    let (record, calls, kept) = supervise(r#"{"key":"demo:A","epoch":4}"#);
    assert_ne!(record["status"], "running", "{record}");
    let claim = calls.iter().position(|call| call.contains("/v1/claim"));
    let release = calls
        .iter()
        .position(|call| call.contains("/v1/release") && call.contains(r#""epoch":4"#));
    assert!(claim.is_some() && claim < release, "{calls:?}");
    assert!(!kept);
}
