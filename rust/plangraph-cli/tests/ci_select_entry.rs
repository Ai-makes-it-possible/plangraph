//! Exercise the pinned entry planner through the installed CLI boundary.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use pg_worker_core::git_test_support::command as git_command;
use serde_json::Value;

#[path = "ci_select_entry/execute.rs"]
mod execute;
#[path = "ci_select_entry/inventory.rs"]
mod inventory;
#[path = "ci_select_entry/merge_batch_windows.rs"]
mod merge_batch_windows;
#[path = "ci_select_entry/page_inputs.rs"]
mod page_inputs;
#[path = "ci_select_entry/queue.rs"]
mod queue;
#[path = "ci_select_entry/replay.rs"]
mod replay;
#[path = "ci_select_entry/selection.rs"]
mod selection;
#[path = "ci_select_entry/test_loss.rs"]
mod test_loss;
#[path = "../../test_support/python.rs"]
mod test_python;
#[path = "ci_select_entry/tree_guards.rs"]
mod tree_guards;
#[path = "ci_select_entry/ui_selection.rs"]
mod ui_selection;

/// Make a Git fixture without using the caller's hooks or configuration.
fn git(root: &Path, args: &[&str]) {
    let output = git_command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Add a checkout-relative file to the fixture.
fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// Call the real entry CLI against both commits with trusted repository helpers.
fn entry(root: &Path, args: &[&str]) -> Output {
    let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(&checkout)
        .env_remove("PG_DSN")
        .arg("ci")
        .arg("entry-set")
        .args(["--base", "HEAD^", "--head", "HEAD", "--root"])
        .arg(root)
        .arg("--python")
        .arg(test_python::command().get_program())
        .args(args)
        .output()
        .unwrap()
}

/// Honor affected Python inputs, references to Python tools, and workspace Rust changes.
#[test]
fn ci_select_entry_pins_the_part_and_keeps_rust_targets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "rust/Cargo.toml",
        "[workspace]\nmembers = [\"fixture\"]\n",
    );
    write(
        root,
        "rust/fixture/Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\n",
    );
    write(root, "rust/fixture/src/lib.rs", "");
    write(
        root,
        "rust/fixture/tests/tool.rs",
        "const TOOL: &str = \"tools/preflight.py\";\n",
    );
    write(root, "tools/preflight.py", "# initial\n");
    write(root, "tests/test_preflight.py", "# fixture\n");
    write(
        root,
        "rust/extra/Cargo.toml",
        "[workspace]\n[package]\nname = 'extra'\n",
    );
    write(
        root,
        "rust/extra/tests/support/shared.rs",
        "const MODULE: &str = \"preflight\";\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "baseline"]);
    write(root, "tools/preflight.py", "# changed\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "tool change"]);

    let output = entry(root, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["paths"], serde_json::json!(["tools/preflight.py"]));
    assert_eq!(plan["suites"]["rust"], true);
    assert_eq!(plan["rust_packages"], serde_json::json!(["fixture"]));
    assert_eq!(
        plan["rust_tests"],
        serde_json::json!([
            [
                "cargo",
                "test",
                "--no-fail-fast",
                "--manifest-path",
                root.join("rust/extra/Cargo.toml").canonicalize().unwrap()
            ],
            [
                "cargo",
                "test",
                "--no-fail-fast",
                "-p",
                "fixture",
                "--test",
                "tool"
            ],
        ])
    );

    let refused = entry(root, &["--run", "--class", "pytest-postgres"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("PG_DSN"));
}

/// Observe the legacy Python replay engine's real skip and failure outcomes through the Rust entry CLI.
#[test]
fn ci_select_entry_replay_publishes_exact_receipts() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("part");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    write(&root, "README.md", "baseline\n");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "baseline"]);
    write(&root, "tests/test_replay.py", "import pytest\n\ndef test_passes():\n    assert True\n\ndef test_skips():\n    pytest.skip('fixture')\n");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "part"]);
    let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let telemetry = temp.path().join("telemetry");
    let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(checkout)
        .env("PLANGRAPH_CI_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .env("PLANGRAPH_TELEMETRY_DIR", &telemetry)
        .args([
            "ci",
            "entry-set",
            "--base",
            "HEAD^",
            "--head",
            "HEAD",
            "--root",
        ])
        .arg(&root)
        .arg("--python")
        .arg(test_python::command().get_program())
        .args(["--replay", "--environment", "default"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let folders = std::fs::read_dir(telemetry.join("entry-replay")).unwrap();
    let [folder]: [_; 1] = folders
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .try_into()
        .unwrap();
    let receipt: Value =
        serde_json::from_slice(&std::fs::read(folder.path().join("default.json")).unwrap())
            .unwrap();
    assert_eq!(
        receipt["inventory"]["python"],
        serde_json::json!(["tests/test_replay.py"])
    );
    assert_eq!(
        receipt["observations"]["tests/test_replay.py::test_passes"],
        serde_json::json!(vec!["pass"; 5])
    );
    assert_eq!(
        receipt["observations"]["tests/test_replay.py::test_skips"],
        serde_json::json!(vec!["skip"; 5])
    );
    assert_eq!(receipt["attempts"].as_array().unwrap().len(), 5);
}

/// Reject Windows replay when the machine cannot reproduce the native environment.
#[test]
fn ci_select_entry_replay_rejects_the_wrong_platform() {
    if !cfg!(windows) {
        let temp = tempfile::tempdir().unwrap();
        let result = entry(temp.path(), &["--replay", "--environment", "windows"]);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("native Windows host"));
    }
}

/// A pushed merge can skip heavy tests only when every first-parent change is text.
#[test]
fn ci_select_pushed_merge_checks_the_first_parent_diff() {
    for (path, text_only) in [
        ("docs/note.md", true),
        ("skills/example/evals/evals.json", true),
        ("docs/ci-watch.md", false),
        ("src/module.py", false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-q"]);
        write(root, "README.md", "base\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let branch = git_command(root)
            .args(["branch", "--show-current"])
            .output()
            .unwrap();
        let branch = std::str::from_utf8(&branch.stdout).unwrap().trim();
        git(root, &["checkout", "-qb", "part"]);
        write(root, path, "new\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "part"]);
        git(root, &["checkout", "-q", branch]);
        git(root, &["merge", "--no-ff", "--no-edit", "part"]);
        let status = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root)
            .env("GITHUB_SHA", "HEAD")
            .env_remove("GITHUB_OUTPUT")
            .args([
                "ci", "select", "--event", "push", "--base", "HEAD^1", "--head", "HEAD",
            ])
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stderr)
        );
        let output = String::from_utf8(status.stdout).unwrap();
        assert_eq!(
            output.contains("evidence=text-only merge"),
            text_only,
            "{path}: {output}"
        );
    }
}

/// Infer suites from the complete rename-split PR diff.
#[test]
fn ci_select_pr_rename_to_docs_keeps_the_old_code_suite() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q"]);
    write(root, "src/module.py", "# fixture\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "code"]);
    std::fs::create_dir(root.join("docs")).unwrap();
    git(root, &["mv", "src/module.py", "docs/module.md"]);
    git(root, &["commit", "-qm", "rename"]);
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env_remove("GITHUB_OUTPUT")
        .env_remove("GITHUB_STEP_SUMMARY")
        .args([
            "ci",
            "select",
            "--event",
            "pull_request",
            "--base",
            "HEAD^",
            "--head",
            "HEAD",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("pytest=true\n"));
}

/// An octopus merge skips heavy jobs only when all of its changes are text.
#[test]
fn ci_select_pushed_octopus_merge_checks_every_leg() {
    for second in ["docs/second.md", "src/second.py"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-qb", "main"]);
        write(root, "README.md", "base\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        for (branch, file) in [("docs-part", "docs/first.md"), ("second-part", second)] {
            git(root, &["checkout", "-qb", branch, "main"]);
            write(root, file, "fixture\n");
            git(root, &["add", "."]);
            git(root, &["commit", "-qm", "part"]);
        }
        git(root, &["checkout", "-q", "main"]);
        git(
            root,
            &["merge", "--no-ff", "--no-edit", "docs-part", "second-part"],
        );
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root)
            .env("GITHUB_SHA", "HEAD")
            .env_remove("GITHUB_OUTPUT")
            .args([
                "ci", "select", "--event", "push", "--base", "HEAD^1", "--head", "HEAD",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).contains("evidence=text-only merge"),
            second.ends_with(".md")
        );
    }
}

/// A path Git can represent but UTF-8 cannot must never establish a text-only run.
#[cfg(unix)]
#[test]
fn ci_select_invalid_utf8_is_not_text_only_evidence() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-qb", "main"]);
    write(root, "README.md", "base\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["checkout", "-qb", "part"]);
    std::fs::write(
        root.join(OsString::from_vec(b"note-\xff.md".to_vec())),
        b"fixture",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "part"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["merge", "--no-ff", "--no-edit", "part"]);
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env("GITHUB_SHA", "HEAD")
        .env_remove("GITHUB_OUTPUT")
        .args([
            "ci", "select", "--event", "push", "--base", "HEAD^1", "--head", "HEAD",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("evidence=text-only merge"));
}
