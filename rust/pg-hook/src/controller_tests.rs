use super::*;
use serde_json::json;

#[test]
fn controller_declines_whole_suite_commands_with_the_remote_command() {
    for command in [
        "cargo test",
        "cargo test > fixture.log",
        "pytest > tests/output.py",
        "cd rust && timeout 900 cargo test --workspace",
        "python3 -m pytest -q",
        "bash -c 'cargo test'",
    ] {
        let payload = json!({"tool_name":"Bash","tool_input":{"command": command}});
        let denial = refusal(payload.to_string().as_bytes(), "worker-a").unwrap();
        assert!(denial.contains("plangraph host-run --host worker-a ."));
    }
}

#[test]
fn controller_allows_targeted_tests_and_commands_that_only_quote_them() {
    for command in [
        "cargo test -p worker-core --test the_fixture",
        "cargo test -p worker-core test_one",
        "cargo test -p worker-core",
        "pytest -q tests/test_queue.py",
        "printf '%s' 'cargo test'",
    ] {
        let payload = json!({"tool_name":"Bash","tool_input":{"command": command}});
        assert!(
            refusal(payload.to_string().as_bytes(), "worker-a").is_none(),
            "{command}"
        );
    }
}
