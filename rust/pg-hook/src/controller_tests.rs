use super::*;
use serde_json::json;

#[test]
fn controller_declines_whole_suite_commands_with_the_remote_command() {
    for command in [
        "cargo test",
        "cargo test > fixture.log",
        "cargo test 2>fixture.log",
        "cargo test 2>&1",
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

#[test]
fn pytest_option_values_do_not_count_as_test_selectors() {
    for command in [
        "pytest -c fixture.py",
        "python3 -m pytest --ignore tests/test_example.py",
        "pytest --junitxml tests/report.py",
        "pytest -k ''",
    ] {
        let payload = json!({"tool_name":"Bash","tool_input":{"command":command}});
        assert!(
            refusal(payload.to_string().as_bytes(), "worker-a").is_some(),
            "{command}"
        );
    }
    for command in [
        "pytest -c fixture.py tests/test_example.py",
        "pytest -kcontract",
        "pytest -mcontract",
    ] {
        let payload = json!({"tool_name":"Bash","tool_input":{"command": command}});
        assert!(
            refusal(payload.to_string().as_bytes(), "worker-a").is_none(),
            "{command}"
        );
    }
}

#[test]
fn controller_routes_workspace_cargo_and_nextest_runs() {
    for command in [
        "cargo test --workspace -p fixture",
        "cargo nextest run --workspace",
        "cargo nextest run --workspace -E 'all()'",
        "cargo +stable nextest run",
    ] {
        let payload = json!({"tool_name":"Bash","tool_input":{"command":command}});
        let denial = refusal(payload.to_string().as_bytes(), "worker-a")
            .unwrap_or_else(|| panic!("allowed {command}"));
        assert!(
            denial.contains("plangraph host-run --host worker-a"),
            "{denial}"
        );
        if command.contains("nextest") {
            assert!(denial.contains("cargo nextest run"), "{denial}");
        }
    }
    for command in [
        "cargo test --workspace named_test",
        "cargo nextest run -p fixture",
    ] {
        let payload = json!({"tool_name":"Bash","tool_input":{"command":command}});
        assert!(
            refusal(payload.to_string().as_bytes(), "worker-a").is_none(),
            "{command}"
        );
    }
}

/// Inspect eval script arguments at the top level and in a shell command.
#[test]
fn beta_regression_controller_eval() {
    for command in ["eval 'cargo test'", "bash -c 'eval cargo test'"] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
}

/// Count positive test names without interpreting libtest option values as names.
#[test]
fn beta_regression_controller_binary_filters() {
    for command in [
        "cargo test -- --test-threads 1",
        "cargo test -- --skip named_test",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
    for command in [
        "cargo test -- --exact named_test",
        "cargo test -- named_test",
        "cargo test -- --test-threads 1 named_test",
    ] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
}

/// Route display options and all-test expressions remotely, while keeping named tests local.
#[test]
fn beta_regression_controller_cargo_option_values() {
    for command in [
        "cargo test --color always",
        "cargo test --message-format json",
        "cargo nextest run --filter-expr 'all()'",
        "cargo nextest run --failure-output never",
        "cargo nextest run --success-output immediate",
        "cargo nextest run --archive-file fixture.tar.zst",
        "cargo nextest run --extract-to fixture",
        "cargo nextest run --workspace-remap fixture",
        "cargo nextest run --binaries-metadata fixture.json",
        "cargo nextest run --cargo-metadata fixture.json",
        "cargo nextest run -E 'test(named) | all()'",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
    for command in [
        "cargo test --color always named_test",
        "cargo nextest run -E 'test(named_test)'",
        "cargo nextest run --archive-file fixture.tar.zst named_test",
        "cargo nextest run --failure-output never named_test",
        "cargo nextest run --filter-expr='test(=named_test)'",
        "cargo nextest run -E'test(named_test)'",
    ] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
}
