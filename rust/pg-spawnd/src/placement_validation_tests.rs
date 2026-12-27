use super::*;

/// Observe the deadline passed to the adapter by both production spawn entry points.
#[cfg(unix)]
#[test]
fn both_spawn_entry_points_bind_the_outer_batch_deadline() {
    use serde_json::json;
    use std::{ffi::OsString, process::Command};

    const FIXTURE: &str = "PG_TEST_SPAWN_ADAPTER_DEADLINE";
    let Some(state) = std::env::var_os(FIXTURE) else {
        let temp = tempfile::tempdir().unwrap();
        let adapter = temp.path().join("adapter");
        pg_worker_core::executable_test_support::write_private_executable(
            &adapter,
            r#"#!/bin/sh
test "$3" = spawn || exit 99
printf '{"run_id":"run-fixture","status":"completed","deadline":"%s"}' "${PG_SPAWND_BATCH_ADAPTER_UNTIL-}"
"#,
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env_clear()
            .env(FIXTURE, temp.path())
            .env("PG_SPAWND_ADAPTER", adapter)
            .env(crate::adapter::BATCH_ADAPTER_UNTIL, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let state = Path::new(&state);

    for batch in [false, true] {
        let mut card = json!({"run_kind":"native-codex","repo":state});
        if batch {
            card["batch_steps"] = json!({});
        }
        let argv = [
            "--state",
            state.to_str().unwrap(),
            "spawn",
            "--wait=1",
            "--card",
            &card.to_string(),
            "--",
            "fixture",
        ]
        .map(OsString::from);
        let request = json!({"card":card,"prompt":"fixture","wait_seconds":1});
        let start = chrono::Utc::now().timestamp();
        let mut cli = Vec::new();
        assert_eq!(
            crate::run_query_cli::installed(&argv, &mut cli),
            Some(Ok(0))
        );
        let placed = native_spawn(state, request.as_object().unwrap())
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let end = chrono::Utc::now().timestamp();
        for row in [serde_json::from_slice::<Value>(&cli).unwrap(), placed] {
            let deadline = row["deadline"].as_str().unwrap();
            if batch {
                let until = deadline.parse::<i64>().unwrap();
                // The outer deadline covers SSH staging and cleanup as well as registration.
                assert!((start + 2400..=end + 2400).contains(&until), "{row}");
            } else {
                assert!(deadline.is_empty(), "{row}");
            }
        }
    }
}

#[test]
fn batch_fix_checkout_adapter_refuses_a_nonstring_leg_before_spawning() {
    let state = tempfile::tempdir().unwrap();
    let args = serde_json::json!({
        "card":{"cwd":"fixture-checkout"}, "prompt":"fixture",
        "leg":{"id":"fixture-leg"}, "wait_seconds":1e200
    });
    let error = checkout_spawn(state.path(), args.as_object().unwrap())
        .expect_err("the checkout adapter cannot pass a non-string leg")
        .into_error_data();
    assert!(error.message.contains("leg"), "{}", error.message);
}

#[test]
fn batch_fix_route_adapter_refuses_an_invalid_lab_profile_before_admission() {
    const FIXTURE: &str = "PG_INVALID_LAB_CONFIG_FIXTURE";
    let Some(state) = std::env::var_os(FIXTURE) else {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("site.toml");
        std::fs::write(&path, "[lab]\nenabled = true\ndeny_paths = [5]").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(FIXTURE, temp.path())
            .env("PLANGRAPH_SITE_CONFIG", path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let args = serde_json::json!({
        "card":{"cwd":"fixture-checkout"}, "prompt":"fixture", "wait_seconds":1e200
    });
    let error = checkout_spawn(Path::new(&state), args.as_object().unwrap())
        .expect_err("checkout admission must fail before invoking the adapter")
        .into_error_data();
    assert_eq!(error.message, "invalid lab site config");
}
