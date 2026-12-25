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
    fx.git(&["add", "-A"]);
    let tree = fx.git(&["write-tree"]);
    let resolution = fx.git(&[
        "commit-tree",
        &tree,
        "-p",
        "HEAD^1",
        "-p",
        "HEAD^2",
        "-m",
        "resolve",
    ]);
    fx.refuses(&resolution, &[&resolution, "test_keep[-]", "no parity row"]);
}
