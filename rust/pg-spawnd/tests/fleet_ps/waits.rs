use super::*;

/// Each blocking CLI door prints the durable refusal and still returns the JSON record.
#[test]
fn caller_sees_saved_failure_detail() {
    let fleet = Fleet::new();
    publish(
        &fleet.state,
        &json!({"run_id":RUN, "status":"failed", "ended":2,
        "exit_code":8, "error":"base_stale: behind=57"}),
    );
    for args in [
        vec!["wait", RUN],
        vec!["result", RUN],
        vec!["spawn", "--wait=1"],
    ] {
        let out = fleet
            .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(8), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim(),
            "base_stale: behind=57"
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["error"],
            "base_stale: behind=57"
        );
    }
}

/// Blocking spawn keeps settled diagnostics separate from the JSON receipt.
#[test]
fn blocking_spawn_reports_only_failed_writer_diagnostics() {
    let fleet = Fleet::new();
    let failed = json!({
        "run_id": RUN, "status": "failed", "ended": 2, "exit_code": 8,
        "error": "base rejected Bearer fixture-value",
    });
    let completed = json!({
        "run_id": "run-completed", "status": "completed", "ended": 2, "exit_code": 0,
        "error": "stale diagnostic on a completed writer",
    });
    publish(&fleet.state, &failed);
    publish(&fleet.state, &completed);

    let failed_start = json!({"run_id": RUN, "status": "running"});
    let completed_start = json!({"run_id": "run-completed", "status": "running"});
    let diagnostic = "base rejected Bearer [REDACTED]\n";
    for (admitted, expected, code, stderr) in [
        (failed_start.clone(), failed.clone(), 8, diagnostic),
        (
            json!({"writers": [completed_start, failed_start]}),
            json!({"writers": [completed, failed]}),
            8,
            diagnostic,
        ),
        (completed_start, completed, 0, ""),
    ] {
        let out = fleet
            .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
            .env("FIXTURE_SPAWN_ENVELOPE", admitted.to_string())
            .args(["spawn", "--wait=1"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{admitted}: {out:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            expected
        );
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{admitted}");
    }
}

use std::time::Duration;

/// Ended legacy owner rows settle explicit waits and disappear from active ps.
#[test]
fn legacy_owner_statuses_settle() {
    let fleet = Fleet::new();
    for (index, status) in [
        "succeeded",
        "killed",
        "skipped",
        "timed_out",
        "terminated_after_answer",
    ]
    .into_iter()
    .enumerate()
    {
        publish(
            &fleet.owner,
            &json!({
                "run_id":RUN,"role":"implement","run_kind":"native-codex",
                "status":status,"started":1,"ended":2,"exit_code":7,
            }),
        );
        fleet.page(index as u64);
        let row = fleet.query(&["wait", RUN, "--timeout", "0.5"], 7);
        assert_eq!(row["status"], status);
        fleet.page(index as u64 + 1);
        assert_eq!(fleet.query(&["ps", "--active"], 0)["runs"], json!([]));
    }
}

/// A dispatcher cancellation is durable when an older owner observation is still live.
#[test]
fn dispatcher_cancellation_survives_stale_owner_and_outage() {
    let fleet = Fleet::new();
    let receipt = json!({
        "run_id":RUN,"role":"implement","host":"owner-fixture","started":1,
        "overflow_remote":true,"status":"cancelled","ended":3,"exit_code":1,"reason":"cancelled",
    });
    let path = fleet.state.join("runs").join(RUN).join("record.json");
    lifecycle::publish_cancellation_projection(&path, &receipt).unwrap();
    publish(
        &fleet.owner,
        &json!({
            "run_id":RUN,"role":"implement","status":"running","started":1,
        }),
    );
    fleet.page(0);
    assert_eq!(fleet.query(&["wait", RUN, "--timeout", "0.5"], 1), receipt);
    fleet.respond(json!({"error":"host lifecycle query failed"}));
    assert_eq!(fleet.query(&["status", RUN], 1), receipt);

    publish(
        &fleet.owner,
        &json!({"run_id":RUN,"role":"implement","status":"running","started":4}),
    );
    fleet.page(1);
    let resumed = fleet.query(&["status", RUN], 0);
    assert_eq!(resumed["status"], "running");
    assert_eq!(resumed["started"], 4);
    assert!(resumed["ended"].is_null());
}

/// Owner activity cannot reopen a settled dispatcher receipt for the same generation.
#[test]
fn settled_dispatcher_receipt_survives_same_generation_activity() {
    for (status, exit_code, generation, owner_started) in [
        ("completed", 0, None, 1),
        ("failed", 7, Some(2), 1),
        ("orphaned", 1, Some(2), 4),
        ("refused", 2, Some(2), 0),
    ] {
        let fleet = Fleet::new();
        let receipt = json!({
            "run_id":RUN,"role":"implement","host":"owner-fixture","overflow_remote":true,
            "run_kind":"native-codex","status":status,"started":1,"ended":3,"exit_code":exit_code,
            "reason":"fixture settled","generation":generation,
        });
        publish(&fleet.state, &receipt);
        publish(
            &fleet.owner,
            &json!({"run_id":RUN,"role":"implement","status":"running",
                "run_kind":"native-codex","started":owner_started,"generation":generation}),
        );
        fleet.page(0);
        assert_eq!(fleet.query(&["status", RUN], exit_code), receipt);
        fleet.page(1);
        assert_eq!(
            fleet.query(&["wait", RUN, "--timeout", "0.5"], exit_code),
            receipt
        );
        assert_eq!(fleet.query(&["ps", "--active"], 0)["runs"], json!([]));
    }
}

/// A fresh terminal result retains its matching dispatcher refusal detail.
#[test]
fn owner_refusal_preserves_dispatcher_error() {
    let fleet = Fleet::new();
    let refused = json!({
        "run_id":RUN,"role":"implement","run_kind":"native-codex","host":"owner-fixture",
        "started":1,"ended":2,"status":"refused","exit_code":2,"error":"fixture admission refused",
    });
    let mut receipt = refused.clone();
    receipt["overflow_remote"] = json!(true);
    publish(&fleet.state, &receipt);
    let mut legacy_owner = refused.clone();
    legacy_owner.as_object_mut().unwrap().remove("error");
    publish(&fleet.owner, &legacy_owner);
    fleet.page(0);
    let (_daemon, mut shim) = fleet.mcp();
    common::wait_for_owner_cursor(&fleet.state, "owner-fixture", 1);
    let reply = shim.call(
        "tools/call",
        json!({
            "name":"plangraph_agent_result","arguments":{"run_id":RUN},
        }),
    );
    assert_eq!(
        reply["error"]["message"], "fixture admission refused",
        "{reply}"
    );

    receipt["status"] = json!("running");
    for field in ["ended", "exit_code", "error"] {
        receipt.as_object_mut().unwrap().remove(field);
    }
    publish(&fleet.state, &receipt);
    publish(&fleet.owner, &refused);
    fleet.page(1);
    common::wait_for_owner_cursor(&fleet.state, "owner-fixture", 2);
    let row = fleet.query(&["status", RUN], 2);
    assert_eq!(row["error"], "fixture admission refused");
}

/// A concurrent projection publisher may hold the short lock while transport returns.
#[test]
fn owner_projection_retries_publication_lock() {
    let fleet = Fleet::new();
    publish(
        &fleet.owner,
        &json!({
            "run_id":RUN,"role":"implement","run_kind":"native-codex",
            "status":"completed","started":1,"ended":2,"exit_code":0,
        }),
    );
    fleet.page(0);
    let lock = pg_worker_core::lockfile::try_lock(
        &fleet.state.join("run-lifecycle/owner-projection.lock"),
    )
    .unwrap()
    .unwrap();
    let child = fleet
        .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
        .args(["status", RUN])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !fleet.root.path().join("cursor.json").is_file() {
        assert!(
            std::time::Instant::now() < deadline,
            "adapter never queried"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    drop(lock);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["status"], "completed");
}

/// Review scheduling keeps the replacement budget, and queued seats alone return failure.
#[test]
fn installed_spawn_keeps_review_group_wait() {
    let fleet = Fleet::new();
    let output = fleet
        .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
        .env("FIXTURE_REVIEW_GROUP", "1")
        .args(["spawn", "--role", "review", "--wait=2", "--", "fixture"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["seats"][1]["run_id"], "run-replacement");

    let output = fleet
        .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
        .env(
            "FIXTURE_SPAWN_ENVELOPE",
            r#"{"seats":[{"status":"queued"}]}"#,
        )
        .args(["spawn", "--wait", "0.5"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

/// Poll all admitted leaves before waiting again and bind refresh to the same release.
#[test]
fn installed_spawn_refreshes_all_leaves_with_sibling_publisher() {
    let fleet = Fleet::new();
    publish(
        &fleet.state,
        &json!({"run_id":"run-local","status":"running","started":1}),
    );
    publish(
        &fleet.owner,
        &json!({
            "run_id":RUN,"role":"implement","run_kind":"native-codex",
            "status":"completed","started":1,"ended":2,"exit_code":0,
        }),
    );
    fleet.page(0);
    let output = fleet
        .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
        .env(
            "FIXTURE_SPAWN_ENVELOPE",
            json!({"writers":[
                {"run_id":"run-local","status":"running"},
                {"run_id":RUN,"status":"running"},
                {"run_id":"run-queued","status":"queued"},
            ]})
            .to_string(),
        )
        .args(["spawn", "--wait", "0.25"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["writers"][0]["status"], "running");
    assert_eq!(row["writers"][1]["status"], "completed");
    assert_eq!(row["writers"][2]["status"], "queued");
    let expected = fs::canonicalize(env!("CARGO_BIN_EXE_pg-spawnd")).unwrap();
    let publisher = fs::read_to_string(fleet.root.path().join("publisher")).unwrap();
    assert_eq!(Path::new(publisher.trim()), expected);
}

/// Negative spawn waits submit immediately, while explicit wait rejects them as a value error.
#[test]
fn installed_negative_wait_arguments() {
    let fleet = Fleet::new();
    let run = fleet.query(&["spawn", "--wait", "-0.5"], 0);
    assert_eq!(run["run_id"], RUN);
    let output = fleet
        .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
        .args(["wait", RUN, "--timeout=-0.5"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stderr, b"timeout must be nonnegative\n");
}
