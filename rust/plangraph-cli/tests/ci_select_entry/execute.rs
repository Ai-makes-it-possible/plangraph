use super::{entry, git, write};
use std::process::Command;

/// Parallel landing tests share one leased Cargo build when no CLI is preconfigured.
#[cfg(unix)]
#[test]
fn ci_select_landing_modes_share_one_fixture_build() {
    assert_shared_cli_build(
        &[
            "tests/test_landing_modes.py::test_an_unknown_mode_is_refused_before_anything_is_asked_of_github",
            "tests/test_landing_modes.py::test_single_pr_refuses_a_train_of_several_parts",
        ],
        None,
    );
}

/// Both workers acquire the remote prompt CLI during pytest setup through the session fixture.
#[cfg(unix)]
#[test]
fn remote_prompt_setup_shares_one_fixture_build() {
    for input in ["PLANGRAPH_BUILD_MOUNTS", "PLANGRAPH_ADMITTED_CARGO_TARGET"] {
        assert_shared_cli_build(
            &[
                "--dist=each",
                "--setup-only",
                "--debug=/dev/null",
                "tests/test_spawner_overflow.py::test_remote_prompt_bytes[newline]",
            ],
            Some(input),
        );
    }
}

/// Isolate pytest from host placement and verify its shared checkout build.
#[cfg(unix)]
fn assert_shared_cli_build(args: &[&str], placement_input: Option<&str>) {
    use std::{env, fs, path::Path};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let executable = env!("CARGO_BIN_EXE_plangraph");
    let artifact = serde_json::json!({"reason": "compiler-artifact", "target": {"name": "plangraph"}, "executable": executable});
    write(root, "artifact.json", &artifact.to_string());
    pg_worker_core::executable_test_support::write_executable(
        root.join("cargo"),
        r#"#!/bin/sh
printf '%s\n' "$1" >> "$LANDING_CARGO_CALLS"
case "$1" in
  build) cat "$LANDING_CARGO_ARTIFACT" ;;
  run) exec "$LANDING_FIXTURE_CLI" ci executable ;;
  *) exit 8 ;;
esac
"#,
    );
    // PATH and the sibling of PG_JAIL_BIN both resolve to the fail-closed double.
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        r#"#!/bin/sh
printf '%s %s %s\n' "$PYTEST_XDIST_WORKER" "$0" "$*" >> "$FIXTURE_PLACEMENT_CALLS"
printf '%s\n' 'disk_low: fixture refused placement before Cargo' >&2
exit 2
"#,
    );
    let calls = root.join("calls");
    let probes = root.join("placement-calls");
    let workers = root.join("workers");
    let mut python = super::test_python::command();
    let path = python
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .unwrap()
        .1
        .unwrap();
    let paths =
        env::join_paths(std::iter::once(root.to_path_buf()).chain(env::split_paths(path))).unwrap();
    pg_worker_core::git_test_support::set_fixture_home(&mut python, root);
    python
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("PATH", paths)
        .env("PG_JAIL_BIN", root.join("pg-jail"))
        .env("FIXTURE_PLACEMENT_CALLS", &probes)
        .env("LANDING_CARGO_CALLS", &calls)
        .env("LANDING_CARGO_ARTIFACT", root.join("artifact.json"))
        .env("LANDING_FIXTURE_CLI", executable)
        .env_remove("CARGO_MANIFEST_DIR")
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
        .env_remove("PLANGRAPH_TEST_CLI")
        .env_remove("PYTEST_ADDOPTS")
        .env_remove("PYTEST_SHARD");
    match placement_input {
        Some("PLANGRAPH_BUILD_MOUNTS") => {
            python.env("PLANGRAPH_BUILD_MOUNTS", root.join("mount"));
        }
        Some("PLANGRAPH_ADMITTED_CARGO_TARGET") => {
            python.env("CARGO_MANIFEST_DIR", root).env(
                "PLANGRAPH_ADMITTED_CARGO_TARGET",
                serde_json::json!({"primary": root.join("pinned-target")}).to_string(),
            );
        }
        _ => {}
    }
    // Session fixtures run before Python's function-scoped placement responder.
    pg_worker_core::git_test_support::configure_publication_build(
        &mut python,
        &root.join("cargo-target"),
        &root.join("state"),
    );
    let output = python
        .args(["-m", "pytest", "-q", "-n", "2", "--basetemp"])
        .arg(&workers)
        .args(args)
        .output()
        .unwrap();
    let builds = fs::read_to_string(calls).unwrap_or_default();
    let placement = fs::read_to_string(&probes).unwrap_or_default();
    let status = output.status;
    eprintln!("{placement_input:?}: pytest={status} builds={builds:?} placement={placement:?}");
    assert!(status.success(), "{output:?}");
    assert_eq!(builds, "build\n", "{output:?}");
    assert!(!probes.try_exists().unwrap(), "{placement}");
    if placement_input.is_some() {
        assert_worker_setups(&output, args.last().unwrap());
        let published = fs::read_to_string(workers.join("train-cli-path")).unwrap();
        let lease = workers.join("train-cli-path.plangraph-lock");
        assert_eq!(published, executable);
        assert!(lease.is_file());
        eprintln!("shared executable={published} lease={}", lease.display());
    }
}

/// Count successful setup reports from each xdist worker for the required node.
#[cfg(unix)]
fn assert_worker_setups(output: &std::process::Output, node: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let setup = format!("'rep': <TestReport '{node}' when='setup'");
    let queued = stderr
        .lines()
        .filter(|line| line.contains("queuing testreport") && line.contains(&setup));
    assert_eq!(queued.count(), 2, "{stderr}");
    for worker in ["gw0", "gw1"] {
        let report = format!(
            "queuing testreport(**{{'node': <WorkerController {worker}>, 'rep': <TestReport '{node}' when='setup' outcome='passed'>}})"
        );
        assert_eq!(stderr.matches(&report).count(), 1, "{stderr}");
        eprintln!("{report}");
    }
}

/// The matrix gate reaches the Rust CLI when pytest runs the module in isolation.
#[test]
fn ci_select_matrix_gate_resolves_its_bridge_in_isolated_pytest() {
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = super::test_python::command()
        .current_dir(checkout)
        .env("PLANGRAPH_CI_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .env_remove("PYTEST_ADDOPTS")
        .env_remove("PYTEST_SHARD")
        .args([
            "-m",
            "pytest",
            "-q",
            "tests/test_split_ci_test_affected_tests.py::test_ci_gate_rejects_failed_pytest_matrix",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Resolve the exact Cargo-built binary for the legacy landing integration harness.
#[test]
fn ci_select_entry_reports_its_exact_fixture_executable() {
    let executable = env!("CARGO_BIN_EXE_plangraph");
    let output = Command::new(executable)
        .args(["ci", "executable"])
        .env_remove("PLANGRAPH_CI_BIN")
        .env_remove("PLANGRAPH_TEST_CLI")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let reported = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        std::fs::canonicalize(reported.trim()).unwrap(),
        std::fs::canonicalize(executable).unwrap()
    );
}

/// Keep an explicitly selected test executable ahead of the CI fixture fallback.
#[test]
fn ci_select_entry_preserves_landing_fixture_cli_precedence() {
    let temp = tempfile::tempdir().unwrap();
    let executable = std::fs::canonicalize(env!("CARGO_BIN_EXE_plangraph")).unwrap();
    let bridge = temp.path().join("fixture bridge");
    std::fs::write(&bridge, "").unwrap();
    for (configured, expected) in [
        (std::path::Path::new(""), &bridge),
        (executable.as_path(), &executable),
    ] {
        let output = Command::new(&executable)
            .current_dir(temp.path())
            .args(["ci", "executable"])
            .env("PLANGRAPH_CI_BIN", bridge.file_name().unwrap())
            .env("PLANGRAPH_TEST_CLI", configured)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let reported = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            std::fs::canonicalize(reported.trim()).unwrap(),
            std::fs::canonicalize(expected).unwrap()
        );
    }
}

/// Find the same-build spawner even when the fixture's PATH excludes it.
#[test]
fn ci_select_entry_reports_the_fixture_spawner_beside_the_bridge() {
    let temp = tempfile::tempdir().unwrap();
    let bridge = temp.path().join("fixture bridge");
    let spawner = bridge.with_file_name(format!("pg-spawnd{}", std::env::consts::EXE_SUFFIX));
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["ci", "executable", "--spawnd"])
            .env("PLANGRAPH_CI_BIN", &bridge)
            .env_remove("PLANGRAPH_TEST_CLI")
            .env_remove("PATH")
            .output()
            .unwrap()
    };
    let absent = run();
    assert!(absent.status.success(), "{absent:?}");
    assert!(absent.stdout.is_empty(), "{absent:?}");
    std::fs::write(&spawner, "fixture").unwrap();
    let present = run();
    assert!(present.status.success(), "{present:?}");
    assert_eq!(
        String::from_utf8(present.stdout).unwrap().trim(),
        spawner.to_str().unwrap()
    );
}

/// Ask Cargo for the checkout CLI, even when an older binary occupies its target directory.
#[test]
fn ci_select_entry_python_bridge_revalidates_the_checkout_binary() {
    let temp = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) {
        "rust/target/debug/plangraph.exe"
    } else {
        "rust/target/debug/plangraph"
    };
    write(temp.path(), name, "stale fixture executable");
    let tools = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    let bridge = std::fs::read_to_string(tools.join("preflight.py")).unwrap();
    write(temp.path(), "tools/preflight.py", &bridge);
    let output = super::test_python::command()
        .current_dir(tools)
        .env_remove("PLANGRAPH_TEST_FLEET_SPAWND")
        .env_remove("PLANGRAPH_CI_BIN")
        .env_remove("CARGO_TARGET_DIR")
        .args(["-c", "import json, runpy, sys; print(json.dumps(runpy.run_path(sys.argv[1])['ci_command']()))"])
        .arg(temp.path().join("tools/preflight.py"))
        .output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let argv: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        argv.starts_with(&["cargo".into(), "run".into()]),
        "{argv:?}"
    );
    assert!(argv.ends_with(&["--".into(), "ci".into()]), "{argv:?}");
}

/// Continue running selected Cargo commands after an earlier command fails.
#[test]
fn ci_select_entry_run_executes_workspace_and_standalone() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "rust/Cargo.toml",
        "[workspace]\nmembers = ['run-main']\nresolver = '2'\n",
    );
    write(
        root,
        "rust/run-main/Cargo.toml",
        "[package]\nname = 'entry-run-main'\nversion = '0.0.0'\nedition = '2021'\n",
    );
    write(root, "rust/standalone/Cargo.toml", "[workspace]\n[package]\nname = 'entry-run-standalone'\nversion = '0.0.0'\nedition = '2021'\n");
    for package in ["run-main", "standalone"] {
        write(root, &format!("rust/{package}/src/lib.rs"), "");
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    write(
        root,
        "rust/run-main/src/lib.rs",
        "#[test]\nfn workspace_fails() { panic!(\"fixture failure\"); }\n",
    );
    write(
        root,
        "rust/standalone/src/lib.rs",
        "#[test]\nfn standalone_runs_after_failure() {}\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "part"]);

    let output = entry(root, &["--run", "--class", "rust"]);
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("test workspace_fails ... FAILED"),
        "{stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("test standalone_runs_after_failure ... ok"),
        "{stdout}\n{stderr}"
    );
    assert!(
        stderr.contains("entry-set: FAIL: cargo test --no-fail-fast -p"),
        "{stderr}"
    );
}

/// Report Python failures and success through the same affected entry execution path.
#[test]
fn ci_select_entry_run_propagates_pytest_exit_status() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    git(root, &["commit", "--allow-empty", "-qm", "base"]);
    for (expression, status) in [("False", 1), ("True", 0)] {
        write(
            root,
            "tests/test_quota_probe.py",
            &format!("def test_quota_probe():\n    assert {expression}\n"),
        );
        git(root, &["add", "tests/test_quota_probe.py"]);
        git(root, &["commit", "-qm", "part"]);
        let output = entry(root, &["--run", "--class", "pytest"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        assert_eq!(
            stderr.contains("entry-set: FAIL:"),
            status == 1,
            "{output:?}"
        );
    }
}
/// Refuse invalid dispatch coordinates and require a token before consulting GitHub.
#[test]
fn ci_select_dispatch_rejects_bad_coordinates_and_missing_tokens() {
    let valid = "a".repeat(40);
    for (repo, actor, head, diagnostic) in [
        (
            "example/project/extra",
            "2",
            valid.as_str(),
            "invalid repository",
        ),
        ("example/project", "0", valid.as_str(), "invalid repository"),
        ("example/project", "2", "HEAD", "invalid repository"),
        (
            "example/project",
            "2",
            valid.as_str(),
            "Actions token is missing",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_remove("GH_TOKEN")
            .args([
                "ci",
                "reuse-full",
                "--repo",
                repo,
                "--repo-id",
                "1",
                "--actor-id",
                actor,
                "--run-id",
                "3",
                "--base",
                &valid,
                "--head",
                head,
                "--merge",
                &valid,
                "--workflow-sha",
                &valid,
            ])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(diagnostic),
            "{output:?}"
        );
    }
}
