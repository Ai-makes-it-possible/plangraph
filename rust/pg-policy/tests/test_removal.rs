//! A deleted Python test case needs a parity row in the commit that deletes it.
#[path = "test_removal/fixture.rs"]
mod fixture;

use fixture::*;
use std::fs;

/// A row for every case passes, with the gate active or not.
#[test]
fn python_test_removal_accepts_complete_parity_table() {
    let rows = [
        row("test_plain", "-"),
        row("TestBox::test_method", "-"),
        row("test_stacked", "0.0"),
        row("test_stacked", "0.1"),
        row("test_stacked", "1.0"),
        row("test_stacked", "1.1"),
        row("test_built", "0"),
        row("test_built", "1"),
        format!(
            "{PY}\ttest_built\t2\tUNREACHABLE\t-\t-\trefused\tthe input type has no such value\n"
        ),
    ];
    let after = &SOURCE[..SOURCE.find("def test_plain").unwrap()];
    for active in [true, false] {
        let (tmp, base) = repo(active, SOURCE);
        write(tmp.path(), PY, after);
        write(tmp.path(), TABLE, &table(&rows));
        commit(tmp.path(), "port\n\nTest-Removal: D-1");
        let (ok, text) = gate(tmp.path(), &base);
        assert!(ok, "active={active}: {text}");
        fs::remove_file(tmp.path().join(TABLE)).unwrap();
        git(tmp.path(), &["add", "-A"]);
        git(tmp.path(), &["commit", "-q", "--amend", "--no-edit"]);
        let (ok, text) = gate(tmp.path(), &base);
        assert_eq!(ok, !active, "active={active}: {text}");
    }
}

/// The refusal names the function without a row.
#[test]
fn python_test_removal_refuses_missing_parity_row() {
    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    write(root, PY, &without_plain());
    let removal = commit(root, "remove\n\nTest-Removal: D-1");
    let (ok, text) = gate(root, &base);
    assert!(!ok, "{text}");
    assert!(text.contains(&format!("{PY}::test_plain")), "{text}");
    assert!(text.contains(&removal), "{text}");
    // A row that arrives later does not count, and neither does one purged again.
    write(root, TABLE, &table(&[row("test_plain", "-")]));
    commit(root, "late row");
    assert!(!gate(root, &base).0);

    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    write(root, PY, &without_plain());
    write(root, TABLE, &table(&[row("test_plain", "-")]));
    commit(root, "port\n\nTest-Removal: D-1");
    assert!(gate(root, &base).0);
    fs::remove_file(root.join(TABLE)).unwrap();
    commit(root, "purge the row");
    let (ok, text) = gate(root, &base);
    assert!(!ok && text.contains("test_plain"), "{text}");
}

/// Each parameter case needs its own row.
#[test]
fn python_test_removal_requires_every_parametrized_case() {
    // Stacked decorators over a module constant: one row per combination.
    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    write(
        root,
        PY,
        &without(
            "@pytest.mark.parametrize(\"left\"",
            "@pytest.mark.parametrize(\"word",
        ),
    );
    let rows = [
        row("test_stacked", "0.0"),
        row("test_stacked", "0.1"),
        row("test_stacked", "1.0"),
    ];
    write(root, TABLE, &table(&rows));
    commit(root, "port\n\nTest-Removal: D-1");
    let (ok, text) = gate(root, &base);
    assert!(!ok && text.contains("test_stacked[1.1]"), "{text}");

    // A shorter constant removes cases of a test that stays; a reorder does not.
    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    write(root, PY, &SOURCE.replace("CASES = [1, 2]", "CASES = [2]"));
    commit(root, "narrow\n\nTest-Removal: D-1");
    let (ok, text) = gate(root, &base);
    assert!(!ok, "{text}");
    for case in ["test_stacked[0.0]", "test_stacked[1.0]"] {
        assert!(text.contains(case), "{text}");
    }
    assert!(!text.contains("test_stacked[0.1]"), "{text}");
    let (tmp, base) = repo(true, SOURCE);
    write(
        tmp.path(),
        PY,
        &SOURCE.replace("CASES = [1, 2]", "CASES = [2, 1]"),
    );
    commit(tmp.path(), "reorder");
    let (ok, text) = gate(tmp.path(), &base);
    assert!(ok, "{text}");

    // A case list the gate cannot read is refused, row or no row.
    for unknown in [
        "import pytest\n\n\n\x40pytest.mark.parametrize(\"x\", build())\ndef test_gone(x):\n    pass\n",
        "import pytest\n\n\n\x40pytest.fixture(params=[1, 2])\ndef size(request):\n    return request.param\n\n\ndef test_gone(size):\n    pass\n",
    ] {
        let (tmp, base) = repo(true, unknown);
        let root = tmp.path();
        write(root, PY, &unknown[..unknown.find("def test_gone").unwrap()].replace("@pytest.mark.parametrize(\"x\", build())\n", ""));
        write(root, TABLE, &table(&[row("test_gone", "-")]));
        commit(root, "port\n\nTest-Removal: D-1");
        let (ok, text) = gate(root, &base);
        assert!(!ok && text.contains("test_gone") && text.contains("cannot be read"), "{text}");
    }
}

/// A row must name a Rust test and label that exist.
#[test]
fn python_test_removal_refuses_missing_rust_test_or_case() {
    let good = row("test_plain", "-");
    for (bad, expected) in [
        (
            good.replace(RUST, "rust/demo/tests/none.rs"),
            "does not exist",
        ),
        (
            good.replace("tests::refuses", "tests::absent"),
            "no Rust test",
        ),
        (
            good.replace("tests::refuses\tred", "tests::helper\thelper"),
            "no Rust test",
        ),
        (
            good.replace("\tred\t", "\toutside\t"),
            "parity-case: outside",
        ),
        (good.replace("\tred\t", "\ttwice\t"), "parity-case: twice"),
        (format!("{good}{good}"), "twice"),
        (
            format!("{good}{}", row("test_keep", "-")),
            "does not delete",
        ),
    ] {
        let (tmp, base) = repo(true, SOURCE);
        let root = tmp.path();
        write(root, PY, &without_plain());
        write(root, TABLE, &table(&[bad]));
        commit(root, "port\n\nTest-Removal: D-1");
        let (ok, text) = gate(root, &base);
        assert!(!ok && text.contains(expected), "{expected}: {text}");
    }
    // The named Rust test must still exist at the tip.
    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    write(root, PY, &without_plain());
    write(root, TABLE, &table(&[good]));
    commit(root, "port\n\nTest-Removal: D-1");
    assert!(gate(root, &base).0);
    write(root, RUST, "");
    commit(root, "drop the Rust test");
    let (ok, text) = gate(root, &base);
    assert!(!ok && text.contains("no Rust test"), "{text}");
}

/// An unreachable case needs a reason.
#[test]
fn python_test_removal_refuses_unreachable_without_reason() {
    for reason in ["", "   ", "-"] {
        let (tmp, base) = repo(true, SOURCE);
        let root = tmp.path();
        write(root, PY, &without_plain());
        let bad = format!("{PY}\ttest_plain\t-\tUNREACHABLE\t-\t-\trefused\t{reason}\n");
        write(root, TABLE, &table(&[bad]));
        commit(root, "port\n\nTest-Removal: D-1");
        let (ok, text) = gate(root, &base);
        assert!(
            !ok && text.contains("test_plain") && text.contains("reason"),
            "{text}"
        );
    }
}

/// Renames keep identities; a file pytest no longer collects loses them.
#[test]
fn python_test_removal_follows_renames() {
    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    git(root, &["mv", PY, "tests/test_renamed.py"]);
    commit(root, "rename");
    let (ok, text) = gate(root, &base);
    assert!(ok, "{text}");
    git(
        root,
        &["mv", "tests/test_renamed.py", "tests/renamed_off.py"],
    );
    commit(root, "stop collecting\n\nTest-Removal: D-1");
    let (ok, text) = gate(root, &base);
    assert!(!ok && text.contains("test_keep"), "{text}");
}

/// A merge resolution that drops a test deletes it.
#[test]
fn resolution_requires_parity_for_the_tests_it_drops() {
    // A deletion inherited from a side branch belongs to that branch's own commit.
    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    git(root, &["checkout", "-qb", "part"]);
    write(root, PY, &without_plain());
    write(root, TABLE, &table(&[row("test_plain", "-")]));
    commit(root, "port on the part\n\nTest-Removal: D-1");
    git(root, &["checkout", "-q", "main"]);
    write(root, "other.txt", "main\n");
    commit(root, "main side");
    git(
        root,
        &["merge", "-q", "--no-ff", "-m", "integrate part", "part"],
    );
    let (ok, text) = gate(root, &base);
    assert!(ok, "{text}");

    // A resolution that drops a test of either parent owns the deletion.
    for gone in ["def test_keep", "def test_part"] {
        let (tmp, base) = repo(true, SOURCE);
        let root = tmp.path();
        git(root, &["checkout", "-qb", "part"]);
        write(
            root,
            PY,
            &format!("{SOURCE}\n\ndef test_part():\n    pass\n"),
        );
        commit(root, "part test");
        git(root, &["checkout", "-q", "main"]);
        write(root, "other.txt", "main\n");
        commit(root, "main side");
        git(root, &["merge", "-q", "--no-ff", "--no-commit", "part"]);
        let merged = fs::read_to_string(root.join(PY)).unwrap();
        write(root, PY, &merged.replace(gone, "def helper"));
        let merge = commit(root, "resolution\n\nTest-Removal: D-2");
        let name = gone.trim_start_matches("def ");
        let (ok, text) = gate(root, &base);
        assert!(
            !ok && text.contains(name) && text.contains(&merge),
            "{text}"
        );
        write(root, TABLE, &table(&[row(name, "-")]));
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "--amend", "--no-edit"]);
        let (ok, text) = gate(root, &base);
        assert!(ok, "{text}");
    }

    // A sync with main that drops a test of the landing base is refused.
    let (tmp, _) = repo(true, SOURCE);
    let root = tmp.path();
    git(root, &["checkout", "-qb", "part"]);
    write(root, "part.txt", "part\n");
    commit(root, "part work");
    git(root, &["checkout", "-q", "main"]);
    write(root, "other.txt", "main\n");
    let base = commit(root, "main advances");
    git(root, &["checkout", "-q", "part"]);
    git(root, &["merge", "-q", "--no-ff", "--no-commit", "main"]);
    write(root, PY, &without_plain());
    let sync = commit(root, "sync with main\n\nTest-Removal: D-2");
    git(root, &["checkout", "-q", "main"]);
    git(
        root,
        &["merge", "-q", "--no-ff", "-m", "integrate part", "part"],
    );
    let (ok, text) = gate(root, &base);
    assert!(
        !ok && text.contains("test_plain") && text.contains(&sync),
        "{text}"
    );
}

/// The writer hook checks a staged merge with both parents, so rows inherited from the
/// merged side do not turn into refusals.
#[test]
fn a_staged_merge_of_main_inherits_the_deletions_of_main() {
    let (tmp, base) = repo(true, SOURCE);
    let root = tmp.path();
    git(root, &["checkout", "-qb", "part"]);
    write(root, "part.txt", "part\n");
    commit(root, "part work");
    git(root, &["checkout", "-q", "main"]);
    // A test added and ported on main after the base: the part never had it.
    write(root, "tests/test_later.py", "def test_later():\n    pass\n");
    commit(root, "a later test");
    fs::remove_file(root.join("tests/test_later.py")).unwrap();
    write(root, PY, &without_plain());
    let later = row("test_later", "-").replace(PY, "tests/test_later.py");
    write(root, TABLE, &table(&[row("test_plain", "-"), later]));
    commit(root, "port on main\n\nTest-Removal: D-1");
    git(root, &["checkout", "-q", "part"]);
    git(root, &["merge", "-q", "--no-ff", "--no-commit", "main"]);
    let tree = git(root, &["write-tree"]);
    let staged = git(root, &["commit-tree", &tree, "-p", "HEAD", "-m", "staged"]);
    let refusals = pg_policy::check_writer_test_removal(root, &base, &staged).unwrap();
    assert!(refusals.is_empty(), "{refusals:?}");
}
