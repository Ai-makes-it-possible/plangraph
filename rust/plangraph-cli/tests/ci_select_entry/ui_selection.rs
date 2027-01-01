//! Selection of the interface's own checks through the command line.

use super::{git, git_command, selection::select, write};
use std::{fs, path::Path};

/// Commit one more file and return the new head.
fn commit(root: &Path, path: &str) -> String {
    write(root, path, path);
    git(root, &["add", path]);
    git(root, &["commit", "-qm", path]);
    let head = git_command(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8(head.stdout).unwrap().trim().to_owned()
}

/// A new repository with one commit; returns that commit.
fn repository(root: &Path) -> String {
    fs::create_dir(root).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.name", "Fixture"]);
    git(root, &["config", "user.email", "fixture@example.invalid"]);
    commit(root, "README.md")
}

/// A pull request and a merge group run the interface's checks when their change reaches them,
/// though a merge group runs every other suite; every other full run runs them.
#[test]
fn ci_select_ui_follows_the_change_of_a_pull_request_and_of_a_merge_group() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let mut base = repository(&root);
    for (path, ui) in [
        ("ui/src/App.tsx", "true"),
        ("rust/sample/src/lib.rs", "false"),
        ("docs/change.md", "false"),
        (".github/workflows/tests.yml", "true"),
        ("tools/new_code_allowlist.txt", "true"),
        ("src/plangraph/web/agents_schema.json", "true"),
        ("rust/plangraph-cli/tests/owner_web/replies.json", "true"),
    ] {
        let head = commit(&root, path);
        let pull = ["--event", "pull_request", "--base", &base, "--head", &head];
        assert_eq!(select(&root, &pull)["ui"], ui, "{path}");
        let full = ["--full", "--base", &base, "--head", &head];
        let queued = select(&root, &[&full[..], &["--event", "merge_group"]].concat());
        assert_eq!(queued["ui"], ui, "{path}");
        assert_eq!(queued["full"], "true", "{path}");
        assert_eq!(queued["rust"], "true", "{path}");
        assert_eq!(select(&root, &full)["ui"], "true", "{path}");
        let range = ["--event", "merge_group", "--base", &base, "--head", &head];
        let narrowed = select(&root, &range);
        if path.starts_with("ui/") || path.starts_with("docs/") {
            assert_eq!(narrowed["full"], "false", "{path}");
            assert_eq!(narrowed["ui"], ui, "{path}");
        } else {
            assert_eq!(narrowed["full"], "true", "{path}");
            assert_eq!(narrowed["ui"], "true", "{path}");
        }
        base = head;
    }
    let unread = "0".repeat(40);
    let args = [
        "--full",
        "--event",
        "merge_group",
        "--base",
        &unread,
        "--head",
        &base,
    ];
    assert_eq!(select(&root, &args)["ui"], "true");
    let pull = [
        "--event",
        "pull_request",
        "--base",
        &unread,
        "--head",
        &base,
    ];
    assert_eq!(select(&root, &pull)["ui"], "true");
}

/// An unknown path and a full run select the interface's checks like every other class, on the
/// safe side. A merge group alone judges its full run by the paths.
#[test]
fn ci_select_ui_is_selected_for_an_unknown_path_and_for_a_labelled_full_run() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let base = repository(&root);
    let unknown = commit(&root, "unknown.file");
    let docs = commit(&root, "docs/change.md");
    let pull = |base: &str, head: &str, labels: &str| {
        let mut args = vec!["--event", "pull_request", "--base-ref", "main"];
        args.extend(["--base", base, "--head", head, "--labels", labels]);
        args.extend(["--pr-number", "1", "--run-id", "1", "--merge", head]);
        select(&root, &args)
    };
    let queued = |base: &str, head: &str| {
        let args = [
            "--full",
            "--event",
            "merge_group",
            "--base",
            base,
            "--head",
            head,
        ];
        select(&root, &args)
    };

    let affected = pull(&base, &unknown, "[]");
    assert_eq!(affected["ui"], "true");
    // The fixture has no Cargo manifest: its plan cannot be counted, so the full archive runs.
    assert!(!affected.contains_key("affected"), "{affected:?}");
    assert_eq!(queued(&base, &unknown)["ui"], "true");

    assert_eq!(pull(&unknown, &docs, "[]")["ui"], "false");
    let labelled = pull(&unknown, &docs, r#"["ci-full"]"#);
    assert_eq!(labelled["full"], "true");
    assert_eq!(labelled["ui"], "true");
    let merged = queued(&unknown, &docs);
    assert_eq!(merged["full"], "true");
    assert_eq!(merged["ui"], "false");
}
