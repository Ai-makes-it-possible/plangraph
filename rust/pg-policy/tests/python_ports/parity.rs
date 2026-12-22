use super::{check, fixture, git, TEST};
use std::{fs, path::Path};
#[path = "parity_merges.rs"]
mod parity_merges;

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
pub(super) fn active(source: &str) -> (tempfile::TempDir, String) {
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
pub(super) fn add_rows(root: &Path, rows: &[String]) {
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
    fs::write(tmp.path().join(TEST), "").unwrap();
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
    assert!(passed, "{text}");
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
    assert!(!passed && text.contains("test_grid [UNREADABLE]"), "{text}");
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

/// Even with the same decorator, removing a named case needs its original row.
#[test]
fn python_test_removal_detects_named_source_changes() {
    let source = "CASES = [\n    1,\n    2,\n]\n@pytest.mark.parametrize('value', CASES)\ndef test_items(value):\n    assert value\n";
    let (tmp, base) = active(source);
    fs::write(tmp.path().join(TEST), source.replace("    1,\n", "")).unwrap();
    let (passed, text) = check(tmp.path(), &base, "reduce the named case list");
    assert!(!passed && text.contains("test_items [0]"), "{text}");
    add_rows(tmp.path(), &[format!("{TEST}\ttest_items\t0\tUNREACHABLE\t-\t-\taccepted\tThe removed value cannot reach the caller")]);
    let (passed, text) = check(tmp.path(), &base, "document the removed row");
    assert!(passed, "{text}");
}

/// Build one native row for a marked replacement in this fixture.
fn native_row(test: &str, case: &str) -> String {
    format!("{TEST}\t{test}\t{case}\t{RUST}\tport::replacement\tpass\taccepted\tThe replacement exercises the decision")
}

/// Each unenumerable source has a single path forward and cannot use UNREACHABLE.
#[test]
fn python_test_removal_accepts_one_unreadable_rust_target() {
    for source in [
        "@for_sizes\ndef test_items(size):\n    assert size\n",
        "@pytest.mark.parametrize('value', values(), ids=make_id)\ndef test_items(value):\n    assert value\n",
        "@pytest.mark.parametrize('value', [1, 2], ids=make_id)\ndef test_items(value):\n    assert value\n",
        "if ENABLED:\n    def test_items():\n        assert True\n",
        "try:\n    import optional\nexcept ImportError:\n    def test_items():\n        assert True\n",
        "with context():\n    def test_items():\n        assert True\n",
    ] {
        let (tmp, base) = active(source);
        fs::write(tmp.path().join(TEST), format!("# harmless\n{source}")).unwrap();
        let (passed, text) = check_collection(tmp.path(), &base, "change a comment");
        assert!(passed, "{source}: {text}");
        fs::remove_file(tmp.path().join(TEST)).unwrap();
        add_rows(tmp.path(), &[format!("{TEST}\ttest_items\tUNREADABLE\tUNREACHABLE\t-\t-\taccepted\tHypothesis")]);
        let (passed, text) = check(tmp.path(), &base, "remove an opaque test");
        assert!(!passed && text.contains("UNREADABLE requires an active Rust test target"), "{source}: {text}");
        add_rust(tmp.path());
        add_rows(tmp.path(), &[native_row("test_items", "UNREADABLE")]);
        let (passed, text) = check(tmp.path(), &base, "document the opaque test at the tip");
        assert!(passed, "{source}: {text}");
    }
}

/// Last definitions win, and equivalent spellings of Python literals preserve collected rows.
#[test]
fn python_test_removal_collects_last_definition_and_prefixed_literals() {
    let first =
        "@pytest.mark.parametrize('value', [0, 1, 2])\ndef test_items(value):\n    assert value\n";
    let latest = r#"
@pytest.mark.parametrize('value', [r'a\x41', b'\x42', 'a' '\u0043'])
def test_items(value):
    assert value
"#;
    let (tmp, base) = active(&format!("{first}{latest}"));
    let equivalent = r#"
@pytest.mark.parametrize("value", ["a\\x41", b"B", "aC"])
def test_items(value):
    assert value
"#;
    fs::write(tmp.path().join(TEST), format!("{first}{equivalent}")).unwrap();
    let (passed, text) = check_collection(tmp.path(), &base, "same cases with different literals");
    assert!(passed, "{text}");
    fs::remove_file(tmp.path().join(TEST)).unwrap();
    let (passed, text) = check(tmp.path(), &base, "remove only the collected definition");
    assert!(
        !passed
            && ["0", "1", "2"]
                .iter()
                .all(|key| text.contains(&format!("test_items [{key}]"))),
        "{text}"
    );
    add_rows(tmp.path(), &["0", "1", "2"].map(|key| format!("{TEST}\ttest_items\t{key}\tUNREACHABLE\t-\t-\taccepted\tThe input path was removed")));
    let (passed, text) = check(tmp.path(), &base, "cover the last definition");
    assert!(passed, "{text}");
}

/// Imported and transitively used fixture params are compared even if only their source changes.
#[test]
fn python_test_removal_detects_fixture_source_changes() {
    for (source, conftest) in [
        ("from support import parameter as alias\ndef test_items(alias):\n    assert alias\n", ""),
        ("import pytest\nfrom support import parameter as alias\n@pytest.fixture\ndef outer(alias):\n    return alias\ndef test_items(outer):\n    assert outer\n", ""),
        ("def test_items():\n    assert True\n", "from support import parameter\n"),
    ] {
        let (tmp, _) = active(source);
        let helper = "import pytest\nVALUES = [\n    1,\n    2,\n]\n@pytest.fixture(params=VALUES, autouse=True)\ndef parameter(request):\n    return request.param\n";
        if !conftest.is_empty() {
            fs::write(tmp.path().join("tests/conftest.py"), conftest).unwrap();
        }
        fs::write(tmp.path().join("tests/support.py"), helper).unwrap();
        git(tmp.path(), &["add", "."]);
        git(tmp.path(), &["commit", "-qm", "fixture inputs"]);
        let base = git(tmp.path(), &["rev-parse", "HEAD"]);
        fs::write(tmp.path().join("tests/support.py"), helper.replace("    1,\n", "")).unwrap();
        let (passed, text) = check(tmp.path(), &base, "fixture source drops a value");
        assert!(!passed && text.contains("test_items [UNREADABLE]"), "{source}: {text}");
        add_rust(tmp.path());
        add_rows(tmp.path(), &[native_row("test_items", "UNREADABLE")]);
        let (passed, text) = check(tmp.path(), &base, "cover the opaque source change");
        assert!(passed, "{source}: {text}");
    }
}

/// Reject stale, duplicate and inactive targets at the exact tip, and allow a literal case row.
#[test]
fn python_test_removal_refuses_bad_table_targets_at_head() {
    let literal_case = "mod port {\n#[test]\nfn replacement() {\n let _rows = [\n // parity-case: pass\n \"\",\n ];\n}\n}\n";
    for (replacement, finding) in [
        (None, "missing Rust file"),
        (
            Some("mod port { fn replacement() {} }"),
            "expected one active Rust test",
        ),
        (
            Some("// parity-case: pass\nmod port { #[test] fn replacement() { assert!(true); } }"),
            "adjacent parity marker",
        ),
        (
            Some("mod port { #[ignore] #[test] fn replacement() {} }"),
            "expected one active Rust test",
        ),
        (
            Some("mod port { #[cfg(any())] #[test] fn replacement() {} }"),
            "expected one active Rust test",
        ),
        (
            Some("#[cfg(any())] mod port { #[test] fn replacement() {} }"),
            "expected one active Rust test",
        ),
        (
            Some("#![cfg(any())]\nmod port { #[test] fn replacement() {} }"),
            "expected one active Rust test",
        ),
        (Some(literal_case), ""),
    ] {
        let (tmp, base) = active(TESTS);
        if let Some(source) = replacement {
            add_rust(tmp.path());
            fs::write(tmp.path().join(RUST), source).unwrap();
        }
        fs::remove_file(tmp.path().join(TEST)).unwrap();
        add_rows(tmp.path(), &[native_row("TestExample::test_old", "-")]);
        let (passed, text) = check(tmp.path(), &base, "port a test");
        assert_eq!(passed, finding.is_empty(), "{finding}: {text}");
        assert!(text.contains(finding), "{finding}: {text}");
        if passed {
            fs::remove_file(tmp.path().join(RUST)).unwrap();
            let (passed, text) = check(tmp.path(), &base, "drop the native replacement");
            assert!(!passed && text.contains("missing Rust file"), "{text}");
        }
    }
    for stale in [false, true] {
        let (tmp, base) = active(TESTS);
        add_rust(tmp.path());
        let row = native_row("TestExample::test_old", "-");
        if stale {
            add_rows(tmp.path(), &[row]);
        } else {
            fs::remove_file(tmp.path().join(TEST)).unwrap();
            add_rows(tmp.path(), &[row.clone(), row]);
        }
        let (passed, text) = check(tmp.path(), &base, "invalid parity rows");
        let diagnostic = if stale {
            "unknown or duplicate removed Python case"
        } else {
            "duplicate parity row"
        };
        assert!(!passed && text.contains(diagnostic), "{text}");
    }
    let (tmp, base) = active(TESTS);
    let library = tmp.path().join("rust/fixture/src");
    fs::create_dir_all(&library).unwrap();
    fs::write(library.join("lib.rs"), "#[cfg(any())]\nmod replacement;\n").unwrap();
    fs::write(library.join("replacement.rs"), literal_case).unwrap();
    fs::remove_file(tmp.path().join(TEST)).unwrap();
    add_rows(
        tmp.path(),
        &[native_row("TestExample::test_old", "-")
            .replace(RUST, "rust/fixture/src/replacement.rs")],
    );
    let (passed, text) = check(tmp.path(), &base, "port into a disabled module");
    assert!(
        !passed && text.contains("disabled or unproven Rust module replacement"),
        "{text}"
    );
}

/// Exercise collection on synthetic Python edits without invoking the separate language freeze.
fn check_collection(root: &Path, base: &str, message: &str) -> (bool, String) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let diagnostics = pg_policy::check_test_removal(root, base, &head).unwrap();
    (diagnostics.is_empty(), diagnostics.join("\n"))
}
