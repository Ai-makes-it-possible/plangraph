use super::{check, fixture, git, TEST};
use std::{fs, path::Path};

const MARKER: &str = "rust/pg-policy/src/python_ports/test_removal.rs";
const TABLE: &str = "docs/test-parity/FIXTURE.tsv";
const HEADER: &str =
    "python_path\tpython_test\tpython_case\trust_path\trust_test\trust_case\tdecision\treason";
const RUST: &str = "rust/fixture/tests/replacement.rs";
const TESTS: &str = "class TestExample:\n    def test_old(self):\n        assert True\n";
const STACKED: &str = "@pytest.mark.parametrize('size', [1, 2])
@pytest.mark.parametrize('flag', [False, True])
def test_grid(size, flag):
    assert size and flag is not None
";

/// Put the activation marker and the old tests in the protected base commit.
fn active(source: &str) -> (tempfile::TempDir, String) {
    let (tmp, _) = fixture();
    fs::create_dir_all(tmp.path().join(MARKER).parent().unwrap()).unwrap();
    fs::write(tmp.path().join(MARKER), "").unwrap();
    fs::write(tmp.path().join(TEST), source).unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "-qm", "policy and tests"]);
    let base = git(tmp.path(), &["rev-parse", "HEAD"]);
    (tmp, base)
}

/// Write the replacement with one marked assertion inside a real Rust test.
fn add_rust(root: &Path) {
    let path = root.join(RUST);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "mod port {\n    #[test]\n    fn replacement() {\n        // parity-case: pass\n        assert_eq!(2 + 2, 4);\n    }\n}\n").unwrap();
}

/// Write rows in the frozen table format under the item's key.
fn add_rows(root: &Path, rows: &[String]) {
    let file = root.join(TABLE);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, format!("{HEADER}\n{}\n", rows.join("\n"))).unwrap();
}

#[test]
fn python_test_removal_accepts_complete_parity_table() {
    let (tmp, base) = active(&format!("{TESTS}\n{STACKED}"));
    add_rust(tmp.path());
    let mut rows = vec![format!("{TEST}\tTestExample::test_old\t-\t{RUST}\tport::replacement\tpass\taccepted\tThe calculation returns four")];
    rows.extend(["0.0", "0.1", "1.0", "1.1"].map(|case| {
        format!("{TEST}\ttest_grid\t{case}\tUNREACHABLE\t-\t-\taccepted\tThe public caller never submits grid rows")
    }));
    add_rows(tmp.path(), &rows);
    fs::remove_file(tmp.path().join(TEST)).unwrap();
    let (passed, text) = check(tmp.path(), &base, "port\n\nTest-Removal: D-7207");
    assert!(passed, "{text}");
    fs::remove_file(tmp.path().join(TABLE)).unwrap();
    let (passed, text) = check(tmp.path(), &base, "remove the evidence");
    assert!(!passed && text.contains("TestExample::test_old"), "{text}");
}

#[test]
fn python_test_removal_refuses_missing_parity_row() {
    let (tmp, base) = active(TESTS);
    fs::write(tmp.path().join(TEST), "# Retained file\n").unwrap();
    let (passed, text) = check(tmp.path(), &base, "remove one test\n\nTest-Removal: D-7207");
    assert!(
        !passed && text.contains(TEST) && text.contains("TestExample::test_old"),
        "{text}"
    );
    add_rows(
        tmp.path(),
        &[format!(
            "{TEST}\tTestExample::test_old\t-\tUNREACHABLE\t-\t-\taccepted\tConcrete invariant"
        )],
    );
    let (passed, text) = check(tmp.path(), &base, "late evidence");
    assert!(!passed && text.contains("TestExample::test_old"), "{text}");
}

#[test]
fn python_test_removal_requires_every_parametrized_case() {
    let (tmp, base) = active(STACKED);
    fs::write(
        tmp.path().join(TEST),
        STACKED
            .replace("[1, 2]", "[2]")
            .replace("[False, True]", "[True, False]"),
    )
    .unwrap();
    add_rows(tmp.path(), &[format!("{TEST}\ttest_grid\t0.0\tUNREACHABLE\t-\t-\taccepted\tGrid size one is no longer reachable")]);
    let (passed, text) = check(tmp.path(), &base, "remove one size and reorder flags");
    assert!(
        !passed && text.contains("0.1") && !text.contains("1.1"),
        "{text}"
    );

    let (tmp, base) = active(&STACKED.replace("[1, 2]", "SIZES"));
    fs::remove_file(tmp.path().join(TEST)).unwrap();
    let (passed, text) = check(tmp.path(), &base, "remove an unenumerable test");
    assert!(
        !passed && text.contains("test_grid") && text.contains("static"),
        "{text}"
    );
}

#[test]
fn python_test_removal_refuses_missing_rust_test_or_case() {
    let (tmp, base) = active(TESTS);
    add_rust(tmp.path());
    for (target, marker) in [("port::absent", "pass"), ("port::replacement", "absent")] {
        fs::remove_file(tmp.path().join(TEST)).unwrap();
        add_rows(tmp.path(), &[format!("{TEST}\tTestExample::test_old\t-\t{RUST}\t{target}\t{marker}\taccepted\tThe calculation returns four")]);
        let (passed, text) = check(tmp.path(), &base, "bad Rust reference");
        assert!(
            !passed && text.contains(target) && text.contains(marker),
            "{text}"
        );
        git(tmp.path(), &["reset", "--hard", &base]);
        add_rust(tmp.path());
    }
}

#[test]
fn python_test_removal_refuses_unreachable_without_reason() {
    let (tmp, base) = active(TESTS);
    fs::remove_file(tmp.path().join(TEST)).unwrap();
    add_rows(
        tmp.path(),
        &[format!(
            "{TEST}\tTestExample::test_old\t-\tUNREACHABLE\t-\t-\taccepted\t "
        )],
    );
    let (passed, text) = check(tmp.path(), &base, "unjustified removal");
    assert!(!passed && text.contains("TestExample::test_old"), "{text}");
}
