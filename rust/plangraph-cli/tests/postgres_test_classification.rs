#[path = "support/fast_check_paths.rs"]
mod cli_paths;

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
