use super::binary;
use serde_json::{json, Value};
use std::{fs, process::Command};

/// Run the real supervisor on an admitted request against a scripted Keeper, and return the
/// run record and the requests the Keeper got. The request names no repository, so a run that
/// gets past its claim fails before any writer turn. `stopped_in` resumes a stopped run whose
/// worktree is that directory, instead of launching one.
fn supervise(claim_reply: &str, stopped_in: Option<&str>) -> (Value, Vec<String>, bool) {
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
        cat >/dev/null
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
    let record_path = run.join("record.json");
    let stop_path = run.join("landing-stop.json");
    let stopped = stopped_in.map(|relative| {
        let cwd = dir.join(relative);
        fs::create_dir_all(&cwd).unwrap();
        fs::write(cwd.join("original.txt"), "work to preserve\n").unwrap();
        let row = json!({"run_id":"run-claimfixture", "status":"stopped",
            "session_id":"fixture-session", "repo":dir, "tool_path":"/missing", "cwd":cwd})
        .to_string();
        fs::write(&record_path, &row).unwrap();
        fs::write(&stop_path, &row).unwrap();
        (cwd, row)
    });
    let (verb, argument) = if stopped.is_some() {
        ("writer-resume", &record_path)
    } else {
        ("native-writer", &request)
    };
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&inherited));
    let output = super::writer_proc::idle(&mut Command::new(binary::spawnd()))
        .arg(verb)
        .arg(argument)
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
    if let Some((cwd, row)) = stopped {
        assert!(!output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains("lane_collision: demo:A is held by claim of fixture-other (epoch 9"));
        assert_eq!(fs::read_to_string(&record_path).unwrap(), row);
        assert_eq!(fs::read_to_string(&stop_path).unwrap(), row);
        assert_eq!(
            fs::read_to_string(cwd.join("original.txt")).unwrap(),
            "work to preserve\n"
        );
        assert_eq!(fs::read_dir(&cwd).unwrap().count(), 1);
        assert!(!run.join("worktree").exists());
        assert!(!run.join("native.log").exists());
        assert!(!dir.join("state/last-codex-writer-start").exists());
    } else {
        assert!(output.status.success(), "{output:?}");
    }
    let record = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
    let calls = fs::read_to_string(calls).unwrap_or_default();
    let kept = run.join("lane-claim.json").exists();
    (record, calls.lines().map(str::to_owned).collect(), kept)
}

const CONFLICT: &str = r#"{"error":"conflict","msg":"demo:A already claimed"}"#;

#[test]
fn a_supervisor_whose_key_is_claimed_is_refused_before_its_writer_starts() {
    let (record, calls, kept) = supervise(CONFLICT, None);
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
    let (record, calls, kept) = supervise(r#"{"key":"demo:A","epoch":4}"#, None);
    assert_ne!(record["status"], "running", "{record}");
    let claim = calls.iter().position(|call| call.contains("/v1/claim"));
    let release = calls
        .iter()
        .position(|call| call.contains("/v1/release") && call.contains(r#""epoch":4"#));
    assert!(claim.is_some() && claim < release, "{calls:?}");
    assert!(!kept);
}

#[test]
fn a_refused_writer_resume_keeps_the_worktree_it_was_admitted_to() {
    let (record, calls, kept) = supervise(CONFLICT, Some("fixture-drive/worktree"));
    assert_eq!(record["status"], "stopped", "{record}");
    assert_eq!(record["session_id"], "fixture-session", "{record}");
    assert!(
        record["cwd"]
            .as_str()
            .unwrap()
            .ends_with("fixture-drive/worktree"),
        "{record}"
    );
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls[0].contains("/v1/claim") && calls[1].ends_with("/v1/show"),
        "{calls:?}"
    );
    assert!(!kept);
}
