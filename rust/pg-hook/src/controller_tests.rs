use super::*;
use serde_json::json;

/// Values consumed by uv belong to its launcher, including with an explicit separator.
#[test]
fn fix3_uv_run_consumes_package_and_group_options() {
    for (flag, value) in [
        ("--no-editable-package", "fixture"),
        ("--upgrade-group", "dev"),
        ("--prerelease-package", "fixture"),
        ("--no-sources-package", "fixture"),
    ] {
        for command in [
            format!("uv run {flag} {value} pytest"),
            format!("uv run {flag} {value} -- python3 -m pytest"),
            format!("uv run {flag}={value} pytest"),
        ] {
            assert_eq!(
                whole_suite(&command, 0),
                Some("python3 -m pytest"),
                "{command}"
            );
        }
        let command = format!("uv run {flag} {value} pytest -k one");
        assert!(whole_suite(&command, 0).is_none(), "{command}");
    }
}

/// Later tests use a successful local directory change within the same shell scope.
#[test]
fn fix3_pytest_uses_the_directory_at_the_command() {
    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path();
    let unit = root.join("tests/unit");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(root.join(".git"), "").unwrap();
    for (cwd, command, broad) in [
        (unit.as_path(), "cd .. && pytest .", true),
        (unit.as_path(), "cd ..; python -m pytest .", true),
        (unit.as_path(), "cd .. &&\npytest .", true),
        (unit.as_path(), "bash -c 'cd .. && pytest .'", true),
        (
            unit.as_path(),
            "command cd -- ../.. && uv run --directory tests pytest .",
            true,
        ),
        (unit.as_path(), "(cd ..); pytest .", false),
        (root, "cd tests/unit && pytest .", false),
        (root, "cd tests/unit && pytest . | cat", false),
        (root, "false && cd tests/unit; pytest .", true),
        (root, "cd tests/unit | pytest .", true),
    ] {
        let payload = json!({"cwd": cwd, "tool_name": "Bash", "tool_input": {"command": command}});
        assert_eq!(
            refusal(payload.to_string().as_bytes(), "worker-a").is_some(),
            broad,
            "{command}"
        );
    }
}

/// Values of pytest's configuration and logging options cannot act as path selectors.
#[test]
fn fix3_pytest_consumes_option_values_and_short_clusters() {
    for command in [
        "pytest --log-file-format tests/test_example.py",
        "pytest --config-file tests/test_example.py",
        "pytest -qc tests/test_example.py",
    ] {
        assert_eq!(
            whole_suite(command, 0),
            Some("python3 -m pytest"),
            "{command}"
        );
    }
    for command in [
        "pytest --log-file-format tests/test_example.py tests/test_queue.py",
        "pytest -qkcontract",
    ] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
}

/// Wrapper options take only their own operands and pass their working directory to the test.
#[test]
fn fix3_shell_wrapper_options_and_working_directory() {
    for command in [
        "stdbuf --output L pytest",
        "xargs --process-slot-var FIXTURE pytest",
        "xargs --eof pytest",
        "ionice --class 2 pytest",
    ] {
        assert_eq!(
            whole_suite(command, 0),
            Some("python3 -m pytest"),
            "{command}"
        );
    }
    let checkout = tempfile::tempdir().unwrap();
    let suite = checkout.path().join("tests");
    let unit = suite.join("unit");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(checkout.path().join(".git"), "").unwrap();
    for (cwd, command, broad) in [
        (unit.as_path(), "env -C .. pytest .", true),
        (unit.as_path(), "env --chdir=.. python -m pytest .", true),
        (suite.as_path(), "env --chdir unit pytest .", false),
        (suite.as_path(), "env --chdir unit pytest .; pytest .", true),
    ] {
        let payload = json!({"cwd": cwd, "tool_name": "Bash", "tool_input": {"command": command}});
        assert_eq!(
            refusal(payload.to_string().as_bytes(), "worker-a").is_some(),
            broad,
            "{command}"
        );
    }
}

#[test]
fn fix2_uv_run_routes_whole_suites() {
    for command in [
        "uv run pytest",
        "uv run --no-project --with-requirements requirements-ci.txt python -m pytest",
        "uv -q run -qp python3 -- python3 -mpytest",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
    for command in ["uv run pytest -k contract", "uv run echo pytest"] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
}

#[test]
fn fix2_cargo_clusters_consume_filter_and_package_values() {
    for command in [
        "cargo nextest run -qE 'all()'",
        "cargo nextest run -qE'all()'",
        "cargo test -qp fixture --workspace",
        "cargo test -qpfixture --all",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
    for command in [
        "cargo test -qpfixture",
        "cargo nextest run -qE 'test(=one)'",
    ] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
}

#[test]
fn fix2_cargo_uses_its_subcommand_and_recognizes_test_aliases() {
    for command in [
        "cargo new test",
        "cargo run --bin test",
        "cargo build --features test",
        "cargo --config test build",
        "cargo nextest list run",
        "cargo t -p fixture",
        "cargo nextest r -E 'test(one)'",
    ] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
    for command in [
        "cargo t",
        "cargo +stable -q --config test t",
        "cargo nextest r",
        "cargo nextest --config-file fixture.toml r",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
}

#[test]
fn fix2_cargo_and_nextest_option_values_are_not_test_names() {
    for command in [
        "cargo test -m rust/Cargo.toml",
        "cargo test -qm rust/Cargo.toml",
        "cargo nextest run --build-jobs 4",
        "cargo nextest run --tool-config-file fixture.toml",
        "cargo nextest run --platform-filter target",
        "cargo nextest run --archive-format tar-zst",
        "cargo nextest run -P fixture",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
    assert!(whole_suite("cargo test -m rust/Cargo.toml one_test", 0).is_none());
}

#[test]
fn fix2_pytest_aliases_and_python_module_forms_follow_the_same_rules() {
    for command in [
        "py.test -q",
        "python3 -m py.test",
        "python3 -mpytest",
        "python -I -W ignore -mpy.test",
    ] {
        assert!(whole_suite(command, 0).is_some(), "{command}");
    }
    for command in [
        "py.test -k test_one",
        "python3 -mpytest tests/test_queue.py",
        "python -c 'print(1)' -m pytest",
    ] {
        assert!(whole_suite(command, 0).is_none(), "{command}");
    }
}

#[test]
fn fix2_pytest_resolves_suite_paths_from_the_working_directory() {
    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path();
    let suite = root.join("tests");
    std::fs::create_dir_all(suite.join("unit")).unwrap();
    std::fs::write(root.join(".git"), "").unwrap();
    std::fs::write(suite.join("unit/test_one.py"), "").unwrap();
    for (cwd, operand, broad) in [
        (root, "tests/", true),
        (root, "./tests/.", true),
        (root, "tests/unit/..", true),
        (root, ".", true),
        (suite.as_path(), "./", true),
        (suite.as_path(), "unit/", false),
        (root, "tests/unit/", false),
        (root, "tests/unit/test_one.py::test_one", false),
    ] {
        let payload = json!({"cwd": cwd, "tool_name": "Bash", "tool_input": {"command": format!("pytest {operand}")}});
        assert_eq!(
            refusal(payload.to_string().as_bytes(), "worker-a").is_some(),
            broad,
            "{cwd:?} {operand}"
        );
    }
    let payload = json!({"cwd": root, "tool_name": "Bash", "tool_input": {"command": "cd tests && pytest ."}});
    assert!(refusal(payload.to_string().as_bytes(), "worker-a").is_some());
}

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

#[path = "controller_review_tests.rs"]
mod review;
