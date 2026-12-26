//! A range that deletes Python test cases passes only with one parity row per case.

#[path = "python_test_parity/fixture.rs"]
mod fixture;

use fixture::{row, unreachable, Fixture, PY, RS};

const PLAIN: &str = "def test_keep():\n    assert True\n\ndef test_gone():\n    assert True\n";
const KEPT: &str = "def test_keep():\n    assert True\n";
const PARAMS: &str = "import pytest\n\n\x40pytest.mark.parametrize(\"a\", [1, 2])\n\x40pytest.mark.parametrize(\"b\", [\"x\", \"y\"])\ndef test_grid(a, b):\n    assert a\n";

#[test]
fn python_test_removal_accepts_complete_parity_table() {
    let params = PARAMS.replace("import pytest\n\n", "");
    let fx = Fixture::new(&format!("import pytest\n{PLAIN}\n{params}"));
    fx.write(PY, "import pytest\ndef test_keep():\n    assert True\n");
    let mut rows = vec![unreachable("test_gone", "-")];
    for case in ["0.0", "0.1", "1.0", "1.1"] {
        rows.push(row("test_grid", case));
    }
    fx.table(&rows);
    let head = fx.commit("port\n\nTest-Removal: D-1");
    assert_eq!(fx.check(&head), Vec::<String>::new());
    let (passed, output) = fx.gate(&head);
    assert!(passed, "{output}");
    fx.git(&["rm", "-q", "docs/test-parity/ITEM.tsv"]);
    fx.git(&["commit", "-qm", "drop the table", "--amend"]);
    let without = fx.git(&["commit-tree", "HEAD^{tree}", "-p", &fx.base, "-m", "port"]);
    fx.git(&["reset", "-q", "--hard", &without]);
    let (passed, output) = fx.gate(&without);
    assert!(!passed, "{output}");
    assert!(output.contains(&format!("{PY}::test_gone[-]")), "{output}");
}

#[test]
fn a_base_before_activation_keeps_its_verdict() {
    let fx = Fixture::inactive(PLAIN);
    fx.write(PY, KEPT);
    let head = fx.commit("port\n\nTest-Removal: D-1");
    assert_eq!(fx.check(&head), Vec::<String>::new());
}

#[test]
fn python_test_removal_refuses_missing_parity_row() {
    let fx = Fixture::new(PLAIN);
    fx.write(PY, KEPT);
    let removal = fx.commit("port\n\nTest-Removal: D-1");
    fx.refuses(
        &removal,
        &[&removal, &format!("{PY}::test_gone[-]"), "no parity row"],
    );

    fx.table(&[row("test_gone", "-")]);
    let late = fx.commit("row in a later commit");
    fx.refuses(
        &late,
        &["no parity row", "matches no case this commit removes"],
    );

    let fx = Fixture::new(PLAIN);
    fx.write(PY, KEPT);
    fx.table(&[row("test_gone", "-")]);
    fx.commit("port with its row");
    fx.git(&["rm", "-q", "docs/test-parity/ITEM.tsv"]);
    let purged = fx.commit("purge the table");
    fx.refuses(&purged, &["test_gone[-]", "does not survive in the head"]);
}

#[test]
fn python_test_removal_requires_every_parametrized_case() {
    let fx = Fixture::new(&format!("{KEPT}\n{PARAMS}"));
    fx.write(PY, KEPT);
    fx.table(&[
        row("test_grid", "0.0"),
        row("test_grid", "0.1"),
        row("test_grid", "1.0"),
    ]);
    let head = fx.commit("delete the grid");
    let refusals = fx.check(&head);
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("test_grid[1.1]"), "{refusals:?}");

    let fx = Fixture::new(&format!("{KEPT}\n{PARAMS}"));
    fx.write(PY, &format!("{KEPT}\n{}", PARAMS.replace("[1, 2]", "[2]")));
    fx.table(&[row("test_grid", "0.0")]);
    let head = fx.commit("drop one row");
    let refusals = fx.check(&head);
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("test_grid[0.1]"), "{refusals:?}");

    let fx = Fixture::new(&format!("{KEPT}\n{PARAMS}"));
    fx.write(
        PY,
        &format!("{KEPT}\n{}", PARAMS.replace("[1, 2]", "[2, 1]")),
    );
    let head = fx.commit("reorder");
    assert_eq!(fx.check(&head), Vec::<String>::new());

    for source in [
        "@pytest.mark.parametrize(\"a\", load())\ndef test_computed(a):\n    pass\n",
        "@pytest.fixture(params=[1, 2])\ndef number(request):\n    return request.param\n\ndef test_computed(number):\n    pass\n",
        "def pytest_generate_tests(metafunc):\n    pass\n\ndef test_computed(a):\n    pass\n",
    ] {
        let fx = Fixture::new(&format!("import pytest\n{KEPT}\n{source}"));
        fx.write(PY, &format!("import pytest\n{KEPT}"));
        let head = fx.commit("delete what cannot be listed");
        fx.refuses(&head, &["test_computed", "cannot be enumerated"]);
    }
}

#[test]
fn a_shrunk_named_parameter_source_is_a_deletion() {
    let source = "import pytest\nCASES = [1, 2]\n\x40pytest.mark.parametrize(\"a\", CASES)\ndef test_named(a):\n    pass\n";
    let fx = Fixture::new(source);
    fx.write(PY, &source.replace("[1, 2]", "[1]"));
    let head = fx.commit("shrink");
    fx.refuses(&head, &["test_named[1]", "no parity row"]);

    let computed = source.replace("[1, 2]", "load(2)");
    let fx = Fixture::new(&computed);
    fx.write(PY, &computed.replace("load(2)", "load(1)"));
    let head = fx.commit("shrink a computed source");
    fx.refuses(&head, &["test_named", "cannot be enumerated"]);
}

#[test]
fn a_renamed_test_file_keeps_its_cases_and_a_hidden_one_does_not() {
    let fx = Fixture::new(PLAIN);
    fx.git(&["mv", PY, "tests/test_renamed.py"]);
    let head = fx.commit("rename");
    assert_eq!(fx.check(&head), Vec::<String>::new());

    let fx = Fixture::new(PLAIN);
    fx.git(&["mv", PY, "tests/helpers.py"]);
    let head = fx.commit("hide from collection");
    fx.refuses(&head, &["test_gone[-]", "test_keep[-]"]);
}

#[test]
fn python_test_removal_refuses_missing_rust_test_or_case() {
    let target = |path: &str, test: &str, case: &str| {
        format!("{PY}\ttest_gone\t-\t{path}\t{test}\t{case}\trefuses\tsame refusal")
    };
    let cases = [
        (target("rust/absent.rs", "ports", "a"), "rust/absent.rs"),
        (target(RS, "absent", "a"), "no test function absent"),
        (target(RS, "helper", "a"), "no test function helper"),
        (target(RS, "ports", "outside"), "parity-case: outside"),
        (target(RS, "ports", "quoted"), "parity-case: quoted"),
        (target(RS, "ports", "twice"), "parity-case: twice"),
        (target(RS, "ignored", "skipped"), "no test function ignored"),
    ];
    for (line, expected) in cases {
        let fx = Fixture::new(PLAIN);
        fx.write(PY, KEPT);
        fx.table(&[line]);
        let head = fx.commit("port");
        fx.refuses(&head, &[expected]);
    }

    let fx = Fixture::new(PLAIN);
    fx.write(PY, KEPT);
    fx.table(&[row("test_gone", "-"), row("test_gone", "-")]);
    let head = fx.commit("duplicate");
    fx.refuses(&head, &["duplicate"]);

    let fx = Fixture::new(PLAIN);
    fx.write(PY, KEPT);
    fx.table(&[row("test_gone", "-"), row("test_never", "-")]);
    let head = fx.commit("stale");
    fx.refuses(
        &head,
        &["test_never[-]", "matches no case this commit removes"],
    );

    let fx = Fixture::new(PLAIN);
    fx.write(PY, KEPT);
    fx.table(&[row("test_gone", "-")]);
    fx.commit("port");
    fx.git(&["rm", "-q", RS]);
    let head = fx.commit("remove the Rust test");
    fx.refuses(&head, &["test_gone[-]", RS]);
}

#[test]
fn python_test_removal_refuses_unreachable_without_reason() {
    for (decision, reason) in [("", "gone"), ("refused", ""), ("refused", "  ")] {
        let fx = Fixture::new(PLAIN);
        fx.write(PY, KEPT);
        fx.table(&[format!(
            "{PY}\ttest_gone\t-\tUNREACHABLE\t-\t-\t{decision}\t{reason}"
        )]);
        let head = fx.commit("port");
        let (passed, output) = fx.gate(&head);
        assert!(!passed, "{output}");
        assert!(output.contains("test_gone"), "{output}");
        assert!(output.contains("blank field"), "{output}");
    }
}

#[test]
fn a_clean_merge_keeps_the_original_deletion_and_a_resolution_owns_its_own() {
    let fx = Fixture::new(PLAIN);
    fx.git(&["checkout", "-qb", "part"]);
    fx.write(PY, KEPT);
    fx.table(&[row("test_gone", "-")]);
    fx.commit("part removes with its row");
    fx.git(&["checkout", "-q", "main"]);
    fx.write("other.txt", "main\n");
    fx.commit("main side");
    fx.git(&["merge", "-q", "--no-ff", "-m", "integrate", "part"]);
    let head = fx.git(&["rev-parse", "HEAD"]);
    assert_eq!(fx.check(&head), Vec::<String>::new());

    fx.write(PY, "def helper():\n    pass\n");
    let resolution = fx.merge_commit("HEAD^1", "HEAD^2");
    fx.refuses(&resolution, &[&resolution, "test_keep[-]", "no parity row"]);
}

/// A clean merge attributes the missing row to the original deletion.
#[test]
fn clean_merge_reports_missing_parity_on_the_original_deletion() {
    let mut fx = Fixture::new(PLAIN);
    fx.write("other.txt", "base\n");
    fx.base = fx.commit("add an independently edited file");
    fx.git(&["checkout", "-qb", "part"]);
    fx.write(PY, KEPT);
    fx.write("other.txt", "part\n");
    let deletion = fx.commit("part deletes a test without a row");
    fx.git(&["checkout", "-q", "main"]);
    fx.write("other.txt", "main\n");
    let main = fx.commit("main edits the same non-test file");
    fx.write("other.txt", "resolved\n");
    fx.write(PY, "def test_keep():\n    assert 1 == 1\n");
    let head = fx.merge_commit(&main, &deletion);
    assert_missing_parity(&fx, &head, &deletion, "test_gone");
}

/// A conflicted merge owns the tests it drops from either parent.
#[test]
fn resolution_requires_parity_for_the_tests_it_drops() {
    let part_test = "def test_part():\n    assert True\n";
    let main_tests = "def test_keep():\n    assert 1 == 1\n\ndef test_main():\n    assert True\n";
    for (dropped, resolved) in [
        ("test_main", format!("{KEPT}\n{part_test}")),
        ("test_part", main_tests.to_owned()),
    ] {
        let fx = Fixture::new(KEPT);
        fx.git(&["checkout", "-qb", "part"]);
        fx.write(PY, part_test);
        let part = fx.commit("part edits the test file");
        fx.git(&["checkout", "-q", "main"]);
        fx.write(PY, main_tests);
        let main = fx.commit("main edits the same test file");
        fx.write(PY, &resolved);
        let resolution = fx.merge_commit(&main, &part);
        assert_missing_parity(&fx, &resolution, &resolution, dropped);
        fx.table(&[row(dropped, "-")]);
        let resolution_with_row = fx.merge_commit(&main, &part);
        assert!(fx.check(&resolution_with_row).is_empty());
    }
}

/// A side-branch sync owes a row only for a dropped landing-base test.
#[test]
fn side_branch_sync_requires_parity_for_a_landing_base_deletion() {
    for drops_base_test in [false, true] {
        let mut fx = Fixture::new(KEPT);
        fx.git(&["checkout", "-qb", "part"]);
        fx.write(PY, PLAIN);
        fx.commit("part adds a test");
        fx.git(&["checkout", "-q", "main"]);
        fx.write("other.txt", "main\n");
        fx.base = fx.commit("main advances");
        fx.git(&["checkout", "-q", "part"]);
        fx.git(&["merge", "--no-commit", "--no-ff", "main"]);
        if drops_base_test {
            fx.git(&["rm", "-q", PY]);
        } else {
            fx.write(PY, KEPT);
        }
        let sync = fx.commit("sync part with main");
        fx.git(&["checkout", "-q", "main"]);
        fx.git(&["merge", "--no-ff", "-m", "integrate part", "part"]);
        let head = fx.git(&["rev-parse", "HEAD"]);
        if drops_base_test {
            assert_missing_parity(&fx, &head, &sync, "test_keep");
        } else {
            assert!(fx.check(&head).is_empty());
        }
    }
}

/// Assert that the native validator identifies exactly the commit and missing case.
fn assert_missing_parity(fx: &Fixture, head: &str, commit: &str, test: &str) {
    assert_eq!(fx.check(head), [format!(
        "FAIL {commit}: {PY}::{test}[-]: deleted Python test case has no parity row in docs/test-parity/<ITEM>.tsv"
    )]);
}
