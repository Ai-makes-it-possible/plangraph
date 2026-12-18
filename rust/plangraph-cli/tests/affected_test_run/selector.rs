use super::{test_python, Fixture};
use pg_worker_core::git_test_support::command;
use serde_json::Value;
use std::{fs, path::Path};

/// Commit fixture revisions without inheriting runner Git settings or hooks.
fn git(root: &Path, args: &[&str]) -> String {
    let output = command(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Write a fixture even when it introduces a new package directory.
fn write(root: &Path, path: &str, source: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, source).unwrap();
}

/// Keep both the plan and test execution visible through the public selector entry point.
#[test]
fn local_python_deletion_selects_only_live_consumers() {
    for survivor in ["dead", "covered", "new", "uncovered", "mixed"] {
        let fixture = Fixture::new();
        let root = &fixture.root;
        git(root, &["init", "-q"]);
        for (path, source) in [
            ("src/fixture/dead.py", "VALUE = 1\n"),
            ("tests/test_removed.py", "from fixture.dead import VALUE\n"),
            ("tests/test_check_file_size.py", "def test_policy(): pass\n"),
            ("src/pytest.py", "import json, os\nif __name__ == '__main__' and os.environ.get('AFFECTED_OUTCOMES'):\n    with open(os.environ['AFFECTED_OUTCOMES'], 'w') as output:\n        json.dump({'workers': False, 'outcomes': {'tests/test_check_file_size.py::test_policy': 'passed'}}, output)\n"),
        ] {
            write(root, path, source);
        }
        let add_reachable = || {
            write(
                root,
                "src/fixture/reachable.py",
                "from fixture.dead import VALUE\n",
            );
            write(
                root,
                "tests/test_reachable.py",
                "from fixture import reachable\n",
            );
        };
        if matches!(survivor, "covered" | "mixed") {
            add_reachable();
        }
        if matches!(survivor, "uncovered" | "mixed") {
            write(
                root,
                "src/fixture/uncovered.py",
                "from fixture.dead import VALUE\n",
            );
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let base = git(root, &["rev-parse", "HEAD"]);
        for path in ["src/fixture/dead.py", "tests/test_removed.py"] {
            fs::remove_file(root.join(path)).unwrap();
        }
        git(root, &["commit", "-qam", "remove leaf code and tests"]);
        let selector = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/affected_tests.py");
        let mut runner = test_python::command();
        runner
            .arg(selector)
            .arg("--root")
            .arg(root)
            .args(["--base", &base, "--local", "--files-only"])
            .env("PLANGRAPH_SPAWN_STATE", fixture.home.path().join("state"))
            .env_remove("PLANGRAPH_MCP_OWNER_RECORD");
        if survivor == "new" {
            add_reachable();
            runner.args(["--changed", "src/fixture/dead.py"]);
        } else if survivor == "dead" {
            runner.args(["--run", "--require-tests", "-n", "0"]);
        }
        let output = runner.output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let plan: Value = serde_json::from_str(stdout.lines().next().unwrap()).unwrap();
        if matches!(survivor, "uncovered" | "mixed") {
            assert_eq!(output.status.code(), Some(1), "{survivor}: {stderr}");
            assert!(plan["reason"]
                .as_str()
                .unwrap()
                .contains("unresolved importers"));
            assert!(stderr.contains("src/fixture/uncovered.py"), "{stderr}");
        } else {
            let mut expected = vec!["tests/test_check_file_size.py"];
            if matches!(survivor, "covered" | "new") {
                expected.push("tests/test_reachable.py");
            }
            assert!(output.status.success(), "{survivor}: {stdout}\n{stderr}");
            assert_eq!(plan["tests"], serde_json::json!(expected));
            if survivor == "dead" {
                assert!(
                    stdout.ends_with("AFFECTED rc=0 batches=1 failed=0\n"),
                    "{stdout}"
                );
            }
        }
    }
}

/// The frozen selector can exclude an explicit Keeper file without a CLI on PATH.
#[test]
fn standalone_local_selector_can_skip_keeper_without_a_cli() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    let keeper = "tests/test_keeper_fixture.py";
    write(root, keeper, "def test_keeper(): pass\n");
    write(root, "src/pytest.py", "");
    let bin = fixture.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|path| path.is_absolute() && path.is_file())
        .expect("Git is required by affected tests");
    std::os::unix::fs::symlink(git, bin.join("git")).unwrap();
    let selector = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/affected_tests.py");
    let output = test_python::command()
        .arg(selector)
        .arg("--root")
        .arg(root)
        .args([
            "--base",
            "unused",
            "--changed",
            keeper,
            "--within",
            keeper,
            "--local",
            "--files-only",
            "--run",
            "--skip-postgres",
            "-n",
            "0",
        ])
        .env("PATH", bin)
        .env_remove("PG_AFFECTED_RUNNER")
        .env_remove("PLANGRAPH_TEST_CLI")
        .env_remove("PLANGRAPH_BIN")
        .env("PLANGRAPH_SPAWN_STATE", fixture.home.path().join("state"))
        .env_remove("PLANGRAPH_MCP_OWNER_RECORD")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(keeper), "{stdout}");
    assert!(
        stdout.ends_with("AFFECTED rc=0 batches=0 failed=0\n"),
        "{stdout}"
    );
}

/// The standalone selector hashes the link itself and tolerates an absent optional classifier.
#[test]
fn standalone_helpers_handle_symlinks_and_missing_classifiers() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    git(root, &["init", "-q"]);
    git(root, &["commit", "-qm", "fixture", "--allow-empty"]);
    let target = fixture.home.path().join("external");
    fs::write(&target, "first").unwrap();
    std::os::unix::fs::symlink(&target, root.join("untracked")).unwrap();
    let output = test_python::command()
        .env("PLANGRAPH_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .arg("-c")
        .arg(
            r#"
import os
from pathlib import Path
import sys
sys.path.insert(0, sys.argv[1])
from affected_tests import tree_hash
from pgtest import postgres_test_source

root, target = map(Path, sys.argv[2:])
before = tree_hash(root)
target.write_text("second")
assert before is not None and tree_hash(root) == before
assert postgres_test_source("tests/test_example.py", "import keeper_util")
assert not postgres_test_source("tests/test_example.py", "import sqlite3\nimport keeper_util")
os.environ["PLANGRAPH_BIN"] = str(target.with_name("missing"))
os.environ["PLANGRAPH_TEST_FLEET_SPAWND"] = os.environ["PLANGRAPH_BIN"]
assert not postgres_test_source("tests/test_example.py", "import keeper_util")
assert postgres_test_source("tests/test_keeper_example.py")
"#,
        )
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools"))
        .arg(root)
        .arg(target)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn python_compatibility_entry_runs_full_and_collection_only_plans() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("src")).unwrap();
    fs::write(
        fixture.root.join("src/pytest.py"),
        "import json, os\nif __name__ == '__main__' and os.environ.get('AFFECTED_OUTCOMES'):\n    with open(os.environ['AFFECTED_OUTCOMES'], 'w') as output:\n        json.dump({'workers': False, 'outcomes': {'test::fixture': 'passed'}}, output)\n",
    ).unwrap();
    let selector = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/affected_tests.py");
    for (extra, final_line) in [
        (vec![], "AFFECTED rc=0 batches=1 failed=0\n"),
        (vec!["--base", ""], "AFFECTED rc=0 batches=1 failed=0\n"),
        (vec!["--collect-only"], "AFFECTED rc=0 batches=0 failed=0\n"),
    ] {
        let output = test_python::command()
            .arg(&selector)
            .arg("--root")
            .arg(&fixture.root)
            .args(["--full", "--run", "-n", "0"])
            .args(extra)
            .env("PLANGRAPH_SPAWN_STATE", fixture.home.path().join("state"))
            .env_remove("PLANGRAPH_MCP_OWNER_RECORD")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{output:?}");
        assert!(stdout.starts_with("{\"tests\": [\"tests\"],"));
        assert!(stdout.ends_with(final_line), "{stdout}");
        assert_eq!(stdout.matches("AFFECTED rc=").count(), 1);
    }
}
