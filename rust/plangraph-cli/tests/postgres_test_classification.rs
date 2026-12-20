#[path = "support/fast_check_paths.rs"]
mod cli_paths;

/// Replay classifies the pinned blob and recognizes explicit paths without reading Git.
#[test]
fn replay_classifier_reads_the_requested_tree_and_short_circuits_explicit_paths() {
    use pg_worker_core::git_test_support;
    use std::{fs, process::Command};

    let repo = tempfile::tempdir().unwrap();
    let run_git = |args: &[&str]| {
        let result = git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    run_git(&["init", "-q"]);
    fs::create_dir(repo.path().join("tests")).unwrap();
    let path = "tests/test_fixture.py";
    fs::write(repo.path().join(path), "from plangraph.keeper import db").unwrap();
    run_git(&["add", path]);
    run_git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "Pinned fixture",
    ]);
    let pinned = run_git(&["rev-parse", "HEAD"]);
    fs::write(repo.path().join(path), "import sqlite3\nimport keeper_util").unwrap();
    run_git(&["add", path]);
    run_git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "SQLite fixture",
    ]);

    for (head, path, expected) in [
        (pinned.as_str(), path, "true"),
        ("HEAD", path, "false"),
        ("missing-revision", "tests/contract/test_missing.py", "true"),
        ("missing-revision", "tests/test_keeper_explicit.py", "true"),
    ] {
        let result = Command::new(cli_paths::plangraph_binary())
            .current_dir(repo.path())
            .args(["postgres-test-source", head, path])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
    }
}

/// The source-only compatibility verb uses the backend predicate without path classification.
#[test]
fn legacy_postgres_source_uses_the_backend_predicate() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    for (source, expected) in [("import sys", "true"), ("import sqlite3", "false")] {
        let mut child = Command::new(cli_paths::plangraph_binary())
            .arg("postgres-keeper-source")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
    }
}

/// The native bridge uses the inventory classifier for explicit and inferred test paths.
#[test]
fn native_classifier_returns_the_expected_boolean() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    for (path, source, expected) in [
        (
            "tests/test_fixture.py",
            "from plangraph.keeper import db",
            "true",
        ),
        (
            "tests/test_fixture.py",
            "import sqlite3\nfrom plangraph.keeper import db",
            "false",
        ),
        (
            "tests/test_fixture.py",
            "import sqlite3\nimport keeper_util",
            "false",
        ),
        (
            "tests/test_fixture.py",
            "import sqlite3\nimport door_util",
            "false",
        ),
        (
            "tests/test_fixture.py",
            "from plangraph import keeper\nimport sqlite3",
            "false",
        ),
        ("tests/test_fixture.py", "import sys", "false"),
        ("tests/contract/test_fixture.py", "import sqlite3", "true"),
        ("tests/test_keeper_explicit.py", "import sqlite3", "true"),
        (
            "nested/tests/test_fixture.py",
            "import keeper_util",
            "false",
        ),
    ] {
        let mut child = Command::new(cli_paths::plangraph_binary())
            .args(["postgres-test-source", path])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
    }
}
