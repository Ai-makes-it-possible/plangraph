use super::{entry, git, write};
use std::process::Command;

/// Resolve the exact Cargo-built binary for the legacy landing integration harness.
#[test]
fn ci_select_entry_reports_its_exact_fixture_executable() {
    let executable = env!("CARGO_BIN_EXE_plangraph");
    let output = Command::new(executable)
        .args(["ci", "executable"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let reported = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        std::fs::canonicalize(reported.trim()).unwrap(),
        std::fs::canonicalize(executable).unwrap()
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
