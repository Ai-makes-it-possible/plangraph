//! Exercise parity attribution on inherited syncs and two-parent resolutions.
use super::{active, add_rows, git, TEST};
use pg_worker_core::git_test_support::command;
use std::{fs, path::Path};

/// Commit the disposable range and return the new immutable tree coordinate.
fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    git(root, &["rev-parse", "HEAD"])
}

/// Start an actual conflicting merge without committing the resolution.
fn conflicted(root: &Path, branch: &str) {
    let result = command(root)
        .args(["merge", "--no-commit", "--no-ff", branch])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("CONFLICT"),
        "{result:?}"
    );
}

/// Provide a spare case disposition for a synthetic test input.
fn row(test: &str, index: &str) -> String {
    format!("{TEST}\t{test}\t{index}\tUNREACHABLE\t-\t-\taccepted\tThe old input path was retired")
}

/// Read the parity verdict through the immutable native range authority.
fn policy(root: &Path, base: &str, head: &str) -> Vec<String> {
    pg_policy::check_test_removal(root, base, head).unwrap()
}

/// A clean replay distinguishes part-side deletions from the change made at resolution.
#[test]
fn resolution_requires_parity_for_the_tests_it_drops() {
    let base_test = "def test_keep():\n    assert True\n";
    let part_test = "def test_part():\n    assert True\n";
    let (tmp, _) = active(base_test);
    let root = tmp.path();
    fs::write(root.join("conflict.txt"), "base\n").unwrap();
    let base = commit(root, "add control file");
    git(root, &["branch", "landing"]);
    git(root, &["checkout", "-qb", "part"]);
    fs::write(root.join("conflict.txt"), "part\n").unwrap();
    fs::write(root.join(TEST), part_test).unwrap();
    let part = commit(root, "replace the landing test on the part");
    git(root, &["checkout", "landing"]);
    fs::write(root.join("conflict.txt"), "landing\n").unwrap();
    commit(root, "change control on landing branch");
    conflicted(root, "part");
    fs::write(root.join("conflict.txt"), "resolved\n").unwrap();
    fs::remove_file(root.join(TEST)).unwrap();
    let resolution = commit(root, "remove the clean replay test");
    let errors = policy(root, &base, &resolution);
    assert!(
        errors
            .iter()
            .any(|line| line.contains(&part) && line.contains("test_keep")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|line| line.contains(&resolution) && line.contains("test_part")),
        "{errors:?}"
    );

    git(root, &["checkout", "-qb", "reviewed", &base]);
    git(root, &["merge", "--no-ff", "--no-commit", "part"]);
    fs::write(root.join(TEST), base_test).unwrap();
    let head = commit(root, "restore the landing test and drop the part test");
    let errors = policy(root, &base, &head);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("test_part"), "{errors:?}");
    add_rows(root, &[row("test_part", "-")]);
    let head = commit(root, "record the resolution after the merge");
    assert!(policy(root, &base, &head).is_empty());
}

/// An inherited main sync accounts only for the landing-base test that finally disappears.
#[test]
fn inherited_sync_requires_only_landing_base_evidence() {
    let base_test = "def test_keep():\n    assert True\n";
    let (tmp, _) = active(base_test);
    let root = tmp.path();
    git(root, &["branch", "landing"]);
    git(root, &["checkout", "-qb", "part"]);
    fs::write(
        root.join(TEST),
        format!("{base_test}\ndef test_part():\n    assert True\n"),
    )
    .unwrap();
    commit(root, "add a part-only test");
    git(root, &["checkout", "landing"]);
    fs::write(root.join("main-note"), "advanced\n").unwrap();
    let base = commit(root, "advance landing");
    git(root, &["checkout", "part"]);
    git(root, &["merge", "--no-commit", "--no-ff", "landing"]);
    fs::remove_file(root.join(TEST)).unwrap();
    let sync = commit(root, "sync loses both tests");
    git(root, &["checkout", "landing"]);
    git(root, &["merge", "--no-ff", "-m", "integrate part", "part"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let errors = policy(root, &base, &head);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains(&sync) && errors[0].contains("test_keep"),
        "{errors:?}"
    );
    add_rows(root, &[row("test_keep", "-")]);
    let head = commit(root, "cover the landing test");
    assert!(policy(root, &base, &head).is_empty());
}

/// Conflicted parents can each contribute a different case at the same local index.
#[test]
fn conflicted_resolution_keeps_both_parent_case_identities() {
    let source =
        "@pytest.mark.parametrize('value', [1])\ndef test_grid(value):\n    assert value\n";
    let (tmp, base) = active(source);
    let root = tmp.path();
    git(root, &["branch", "landing"]);
    git(root, &["checkout", "-qb", "part"]);
    fs::write(root.join(TEST), source.replace("[1]", "[1, 2]")).unwrap();
    commit(root, "part adds its own row");
    git(root, &["checkout", "landing"]);
    fs::write(root.join(TEST), source.replace("[1]", "[1, 3]")).unwrap();
    commit(root, "landing adds another row");
    conflicted(root, "part");
    fs::write(root.join(TEST), source).unwrap();
    let resolution = commit(root, "drop both parent-only rows");
    let errors = policy(root, &base, &resolution);
    assert_eq!(errors.len(), 2, "{errors:?}");
    for case in ["p1:1", "p2:1"] {
        assert!(
            errors
                .iter()
                .any(|line| line.contains(&resolution) && line.contains(case)),
            "{errors:?}"
        );
    }
    add_rows(root, &["p1:1", "p2:1"].map(|case| row("test_grid", case)));
    let head = commit(root, "cover both removed cases");
    assert!(policy(root, &base, &head).is_empty());
}
