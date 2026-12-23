//! A repository holding one Python test file, its Rust port and the parity gate.
use pg_worker_core::git_test_support::command;
use std::{fs, path::Path, process::Command};

/// Run Git against the fixture repository only.
pub(crate) fn git(root: &Path, args: &[&str]) -> String {
    let output = command(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub(crate) const GATE: &str = "rust/pg-policy/src/python_ports/test_removal.rs";
pub(crate) const PY: &str = "tests/test_fixture.py";
pub(crate) const TABLE: &str = "docs/test-parity/ITEM.tsv";
pub(crate) const HEADER: &str =
    "python_path\tpython_test\tpython_case\trust_path\trust_test\trust_case\tdecision\treason\n";
pub(crate) const RUST: &str = "rust/demo/tests/port.rs";
pub(crate) const RUST_SOURCE: &str = r#"#[cfg(test)]
mod tests {
    /// Not a test.
    fn helper() {
        // parity-case: helper
    }

    #[test]
    fn refuses() {
        // parity-case: red
        assert!(true);
        assert!(true); // parity-case: pending
        // parity-case: twice
        // parity-case: twice
    }
}
// parity-case: outside
"#;
pub(crate) const SOURCE: &str = r#"import pytest

CASES = [1, 2]
EXTRA = [(word, len(word)) for word in ("a", "bb")] + [("c", 1)]


def test_keep():
    assert True


def test_plain():
    assert True


class TestBox:
    def test_method(self):
        assert True


@pytest.mark.parametrize("left", ["x", "y"])
@pytest.mark.parametrize("right", CASES)
def test_stacked(left, right):
    assert True


@pytest.mark.parametrize("word,size", EXTRA)
def test_built(word, size):
    assert True
"#;

/// Write one file below the fixture root.
pub(crate) fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Commit everything and return the new revision.
pub(crate) fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "--allow-empty", "-qm", message]);
    git(root, &["rev-parse", "HEAD"])
}

/// A repository whose base carries the gate unless `active` is false.
pub(crate) fn repo(active: bool, python: &str) -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(root, "tools/new_code_allowlist.txt", "");
    if active {
        write(root, GATE, "");
    }
    write(root, PY, python);
    write(root, RUST, RUST_SOURCE);
    let base = commit(root, "base");
    (tmp, base)
}

/// Run the range gate CI runs.
pub(crate) fn gate(root: &Path, base: &str) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(root)
        .args(["--base", base])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    (output.status.success(), text)
}

/// One row that names the fixture's Rust case.
pub(crate) fn row(test: &str, case: &str) -> String {
    format!("{PY}\t{test}\t{case}\t{RUST}\ttests::refuses\tred\trefuse\tsame decision\n")
}

/// A table holding the given rows.
pub(crate) fn table(rows: &[String]) -> String {
    format!("{HEADER}{}", rows.concat())
}

/// The fixture source without the text between two markers.
pub(crate) fn without(from: &str, to: &str) -> String {
    let start = SOURCE.find(from).unwrap();
    let end = SOURCE.find(to).unwrap();
    format!("{}{}", &SOURCE[..start], &SOURCE[end..])
}

/// The fixture source without `test_plain`.
pub(crate) fn without_plain() -> String {
    without("def test_plain", "class TestBox")
}
