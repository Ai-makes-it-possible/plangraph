//! The real selector over affected Rust plans at and above the program limit.

use super::{git, git_command, selection::select, write};
use std::{collections::BTreeMap, path::Path};

/// Mirrors `AFFECTED_PROGRAM_LIMIT` in `ci_select/affected_fit.rs`.
const LIMIT: usize = 100;

fn head(root: &Path) -> String {
    let output = git_command(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A repository with one crate `a` and a commit that adds `tests` test files to it: base and head.
fn crate_with_tests(root: &Path, manifest: bool, tests: usize) -> (String, String) {
    std::fs::create_dir(root).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.name", "Fixture"]);
    git(root, &["config", "user.email", "fixture@example.invalid"]);
    write(root, "README.md", "fixture");
    if manifest {
        write(root, "rust/Cargo.toml", "[workspace]\nmembers = [\"a\"]\n");
        write(
            root,
            "rust/a/Cargo.toml",
            "[package]\nname = \"a\"\nversion = \"0.1.0\"\n",
        );
        write(root, "rust/a/src/lib.rs", "");
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "base"]);
    let base = head(root);
    for index in 0..tests {
        write(root, &format!("rust/a/tests/t{index:03}.rs"), "");
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "head"]);
    (base, head(root))
}

fn pick(root: &Path, event: &str, base: &str, head: &str) -> BTreeMap<String, String> {
    select(root, &["--event", event, "--base", base, "--head", head])
}

/// A plan at the limit runs serially and keeps its package list; one above it takes the full archive:
/// no package list, every Rust suite and the PostgreSQL shards that run the keeper tests.
#[test]
fn a_pull_request_over_the_program_limit_takes_the_full_archive() {
    for (tests, wide) in [(LIMIT - 1, false), (LIMIT, false), (LIMIT + 1, true)] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let (base, head) = crate_with_tests(&root, true, tests);
        let picked = pick(&root, "pull_request", &base, &head);
        assert_eq!(picked["rust"], "true", "{tests}");
        if wide {
            assert!(!picked.contains_key("affected"), "{tests}: {picked:?}");
            assert!(!picked.contains_key("rust-packages"), "{tests}: {picked:?}");
            for key in ["rust-worker", "rust-spike", "pytest-postgres"] {
                assert_eq!(picked[key], "true", "{tests}: {key}");
            }
        } else {
            assert_eq!(picked["affected"], "true", "{tests}");
            assert_eq!(picked["rust-packages"], "a", "{tests}");
        }
    }
}

/// A plan that cannot be read takes the full archive.
#[test]
fn an_unreadable_plan_takes_the_full_archive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let (base, head) = crate_with_tests(&root, false, 1);
    let picked = pick(&root, "pull_request", &base, &head);
    assert_eq!(picked["rust"], "true");
    assert!(!picked.contains_key("affected"), "{picked:?}");
    assert_eq!(picked["pytest-postgres"], "true");
}

/// The count reads the checkout as data: a script of the pull request never runs.
#[cfg(unix)]
#[test]
fn counting_the_plan_never_runs_a_script_of_the_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.invalid"]);
    write(&root, "README.md", "fixture");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    let base = head(&root);
    let marker = temp.path().join("ran");
    let script = format!(
        "import pathlib\npathlib.Path({:?}).write_text('x')\nprint('[]')\n",
        marker.display().to_string()
    );
    write(&root, "tools/preflight.py", &script);
    write(&root, "rust/Cargo.toml", "[workspace]\nmembers = [\"a\"]\n");
    write(
        &root,
        "rust/a/Cargo.toml",
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\n",
    );
    write(&root, "rust/a/src/lib.rs", "");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "head"]);
    let head = head(&root);
    let picked = pick(&root, "pull_request", &base, &head);
    assert_eq!(picked["rust"], "true");
    assert!(!marker.exists(), "the selector ran the checkout's script");
}
