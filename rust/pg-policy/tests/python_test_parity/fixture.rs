//! A disposable repository holding one Python test file and one Rust replacement.

use pg_worker_core::git_test_support::command;
use std::{fs, path::Path, process::Command};

pub const PY: &str = "tests/test_fixture.py";
pub const RS: &str = "rust/fixture.rs";

const RUST: &str = r#"
// parity-case: outside
fn helper() {
    // parity-case: a
}

#[test]
fn ports() {
    let _ = "
    // parity-case: quoted
    ";
    // parity-case: a-row
    // parity-case: twice
    // parity-case: twice
    assert!(true);
}

#[test]
#[ignore]
fn ignored() {
    // parity-case: skipped
}
"#;

/// A row mapping one removed Python case to the fixture's Rust assertion.
pub fn row(test: &str, case: &str) -> String {
    format!("{PY}\t{test}\t{case}\t{RS}\tports\ta-row\trefuses\tsame decision")
}

/// A row for a case whose input the new code cannot receive.
pub fn unreachable(test: &str, case: &str) -> String {
    format!("{PY}\t{test}\t{case}\tUNREACHABLE\t-\t-\trefused\tthe input is no longer read")
}

pub struct Fixture {
    dir: tempfile::TempDir,
    pub base: String,
}

impl Fixture {
    /// A base that carries the parity rule.
    pub fn new(python: &str) -> Self {
        Self::build(python, true)
    }

    /// A base from before the parity rule.
    pub fn inactive(python: &str) -> Self {
        Self::build(python, false)
    }

    fn build(python: &str, active: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut fixture = Self {
            dir,
            base: String::new(),
        };
        fixture.git(&["init", "-q", "-b", "main"]);
        fixture.write(PY, python);
        fixture.write(RS, RUST);
        fixture.write("tools/new_code_allowlist.txt", "");
        if active {
            fixture.write("rust/pg-policy/src/python_ports/test_removal.rs", "");
        }
        fixture.base = fixture.commit("base");
        fixture
    }

    pub fn git(&self, args: &[&str]) -> String {
        let output = command(self.dir.path())
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?} {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn table(&self, rows: &[String]) {
        let header = "python_path\tpython_test\tpython_case\trust_path\trust_test\trust_case\tdecision\treason";
        self.write(
            "docs/test-parity/ITEM.tsv",
            &format!("{header}\n{}\n", rows.join("\n")),
        );
    }

    pub fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Write the chosen resolution as a commit with the given parents.
    pub fn merge_commit(&self, first: &str, second: &str) -> String {
        self.git(&["add", "-A"]);
        let tree = self.git(&["write-tree"]);
        self.git(&[
            "commit-tree",
            &tree,
            "-p",
            first,
            "-p",
            second,
            "-m",
            "resolve",
        ])
    }

    pub fn check(&self, head: &str) -> Vec<String> {
        pg_policy::check_test_parity(self.dir.path(), &self.base, head).unwrap()
    }

    pub fn refuses(&self, head: &str, expected: &[&str]) {
        let refusals = self.check(head).join("\n");
        for text in expected {
            assert!(refusals.contains(text), "{text:?} not in {refusals:?}");
        }
    }

    /// Run the range gate that CI calls.
    pub fn gate(&self, head: &str) -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .current_dir(self.dir.path())
            .args(["--base", &self.base, "--head", head])
            .output()
            .unwrap();
        let text = [output.stdout, output.stderr].concat();
        (
            output.status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }
}
