//! Receipt shape and explicit-worktree dispatch at the daemon MCP boundary.
#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "common/placement.rs"]
mod placement;
use placement::{payload, Fixture};
use serde_json::{json, Value};

#[test]
fn mcp_run_receipts_are_compact_unless_verbose() {
    let mut f = Fixture::new("echo ok", json!("payload"), &[]);
    let args = json!({"prompt":"p","card":{"x":1},"wait_seconds":5});
    let spawned = payload(f.call("spawn", args));
    let id = spawned["run_id"].as_str().unwrap().to_owned();
    let assert_compact = |receipt: &Value| {
        assert_eq!(receipt["run_id"], id);
        assert_eq!(receipt["status"], "completed");
        assert_eq!(receipt["leg"], "leg");
        assert!(receipt["plan"].is_null(), "{receipt}");
        assert!(receipt["wait_cmd"].as_str().unwrap().contains(&id));
        assert!(receipt["record_path"]
            .as_str()
            .unwrap()
            .ends_with("record.json"));
        assert!(
            serde_json::to_string_pretty(receipt)
                .unwrap()
                .lines()
                .count()
                <= 40
        );
    };
    assert_compact(&spawned);
    let verbose_spawn = payload(f.spawn(5.0));
    assert!(verbose_spawn["plan"].is_object(), "{verbose_spawn}");
    for verb in ["status", "result", "cancel"] {
        assert_compact(&payload(f.call(verb, json!({"run_id":id}))));
        let full = payload(f.call(verb, json!({"run_id":id,"verbose":true})));
        assert!(full["plan"].is_object(), "{full}");
    }
}

#[test]
fn explicit_writer_checkout_uses_the_cli_placement_owner() {
    let mut f = Fixture::new("exit 7", Value::Null, &[]);
    let cwd = f.state.path().join("checkout");
    let route = f.state.path().join("route");
    std::fs::write(
        route,
        "#!/bin/sh\n[ \"$3\" = spawn ] || exit 2\nprintf '%s' '{\"run_id\":\"run-worktree\",\"status\":\"running\",\"host\":\"worker\"}'\n",
    )
    .unwrap();
    let receipt = payload(f.call(
        "spawn",
        json!({"prompt":"p","card":{"cwd":cwd,"estimate_tokens":200}}),
    ));
    assert_eq!(receipt["run_id"], "run-worktree");
    assert_eq!(receipt["host"], "worker");
}

/// Exercise the real MCP dispatcher with verbose routing evidence in a fixture adapter.
#[test]
fn route_and_spawn_bound_large_plans_by_default() {
    let mut f = Fixture::new("true", Value::Null, &[]);
    let leg = json!({"id":"leg","harness":"h","model":"m","family":"f"});
    let skipped: Vec<_> = (0..25)
        .map(|n| json!({"leg":format!("skipped-{n}"),"reason":"limited","detail":"x".repeat(1024)}))
        .collect();
    let plan = json!({"first_leg":leg,"legs":[leg],"review_seats":[leg],
                      "skipped":skipped,"candidates":skipped});
    pg_worker_core::executable_test_support::write_executable(
        f.state.path().join("route"),
        format!("#!/bin/sh\nprintf '%s' '{plan}'\n"),
    );
    let args = json!({"prompt":"fixture","card":{"estimate_tokens":10,"item_key":"demo:TEST"},"dry_run":true});
    for verb in ["route", "spawn"] {
        let reply = f.call(verb, args.clone());
        let text = reply["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.len() < 4096, "{verb} emitted {} bytes", text.len());
        let receipt = payload(reply);
        assert_eq!(receipt["first_leg"]["id"], "leg");
        assert_eq!(receipt["review_seats"][0]["id"], "leg");
        assert!(receipt["skipped"]
            .as_str()
            .unwrap()
            .contains("skipped-0:limited"));
        assert_eq!(receipt["skipped_count"], 25);
        assert!(receipt.get("candidates").is_none());
        if verb == "spawn" {
            assert_eq!(receipt["role"], "implement");
            assert_eq!(receipt["item_key"], "demo:TEST");
            assert_eq!(receipt["leg"], "leg");
            assert_eq!(receipt["chosen_leg"]["id"], "leg");
            assert!(receipt["run_id"].is_string());
        }
        let mut verbose_args = args.clone();
        verbose_args["verbose"] = json!(true);
        let full = payload(f.call(verb, verbose_args));
        let full_plan = if verb == "spawn" {
            &full["plan"]
        } else {
            &full
        };
        for key in ["first_leg", "review_seats", "skipped", "candidates"] {
            assert_eq!(full_plan[key], plan[key]);
        }
    }
}
