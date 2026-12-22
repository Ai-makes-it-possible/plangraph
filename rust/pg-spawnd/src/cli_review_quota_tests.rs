use super::*;

/// A recorded provider stop fences only the matching subscription on the real route.
#[cfg(unix)]
#[test]
fn sonnet_quota_fallthrough_keeps_the_other_harness_admitted() {
    let fixture = tempfile::tempdir().unwrap();
    let bin = fixture.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for executable in ["agy", "claude"] {
        pg_worker_core::executable_test_support::write_executable(
            bin.join(executable),
            "#!/bin/sh\nexit 0\n",
        );
    }
    let policy = fixture.path().join("policy.json");
    let paused = serde_json::json!({"allowed_roles":[]});
    std::fs::write(
        &policy,
        serde_json::json!({"paused_harnesses":{
            "opencode":paused, "codex":paused, "qodercli":paused,
            "openrouter":paused, "omniroute":paused,
        }})
        .to_string(),
    )
    .unwrap();
    let commands = test_python::command();
    let path = commands
        .get_envs()
        .find_map(|(name, value)| (name == "PATH").then_some(value))
        .flatten()
        .unwrap();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(path))).unwrap();
    let sonnet = "claude-sonnet-5-5-high";
    let agy = "agy-claude-sonnet-5-5-high";
    let card = r#"{"estimate_tokens":1000}"#;
    for (harness, model, limited, available, agy_state) in [
        ("claude", "claude-sonnet-5-6", sonnet, agy, "ok"),
        ("agy", "claude-sonnet-5-5-high", agy, sonnet, "limited"),
    ] {
        let state = fixture.path().join(harness);
        std::fs::create_dir(&state).unwrap();
        let invoke = |args: &[String]| {
            test_python::command()
                .env("PATH", &path)
                .env("XDG_CONFIG_HOME", fixture.path().join("config"))
                .env("XDG_STATE_HOME", &state)
                .env("PLANGRAPH_ROUTE_POLICY", &policy)
                .env("PLANGRAPH_CATALOG_DB", state.join("catalog.sqlite"))
                .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "1")
                .args(["-m", "plangraph.spawner.cli", "--state"])
                .arg(&state)
                .args(args)
                .output()
                .unwrap()
        };
        let route_args = [
            "route",
            "--json",
            "--role",
            "review",
            "--exclude-family",
            "openai",
            "--card",
            card,
        ]
        .map(String::from);
        let initial = invoke(&route_args);
        assert!(initial.status.success(), "{initial:?}");
        let initial: Value = serde_json::from_slice(&initial.stdout).unwrap();
        let leg = initial["legs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|leg| leg["id"] == limited)
            .expect("provider stop must use the admitted leg");
        assert_eq!(leg["model"], model);
        assert_eq!(leg["harness"], harness);
        let record = crate::runs::create(
            &state,
            &new_run_id(),
            "fixture",
            json!({
                "role":"review",
                "stderr_tail":"Error: 429 rate limit reached. Resets in 1h.",
            }),
            Status::Failed,
        )
        .ok()
        .unwrap();
        let booked = invoke(&quota_args(&record, leg, &Value::Null).unwrap());
        assert!(booked.status.success(), "{booked:?}");
        let routed = invoke(&route_args);
        assert!(routed.status.success(), "{routed:?}");
        let route: Value = serde_json::from_slice(&routed.stdout).unwrap();
        assert_eq!(
            route["agy_quota_states"]["agy:claude-sonnet-5-5"]["state"],
            agy_state
        );
        assert!(route["legs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == available));
        assert!(route["skipped"].as_array().unwrap().iter().any(|row| {
            row["leg"] == limited
                && row["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.starts_with("limited"))
        }));
    }
}
