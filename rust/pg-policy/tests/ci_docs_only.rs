//! Drive the lightweight docs-only verdict using real pinned Git ranges.
use serde_json::json;
use std::{fs, path::Path, process::Command};

/// Commit fixture files with local test identity and no checkout hooks.
fn git(root: &Path, args: &[&str]) -> String {
    let result = pg_worker_core::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

/// Both events accept only their pinned spec range and successful required jobs.
#[test]
fn lightweight_verdict_checks_the_base_owned_rules() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-q"]);
    git(root, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::create_dir_all(root.join("docs/specs")).unwrap();
    fs::write(root.join("docs/specs/example.md"), "spec\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "spec"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    fs::write(
        root.join("docs/specs/TRAIN-SELECTION-MODEL.tree.tsv"),
        "registered Rust input\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "registered input"]);
    let registered = git(root, &["rev-parse", "HEAD"]);
    for event in ["pull_request", "merge_group"] {
        let mut needs = json!({
            "select": { "result": "success", "outputs": { "base": base, "docs-only-head": head }},
            "scrub": { "result": "success" },
            "file-size": { "result": "success" },
            "new-code-lang": { "result": "success" },
            "changelog-docs": { "result": "success" },
            "pytest": { "result": "skipped" }
        });
        let run = |head: &str, needs: &serde_json::Value| {
            Command::new(env!("CARGO_BIN_EXE_pg-policy"))
                .current_dir(root)
                .args(["--docs-only-gate", event, &base, head, &needs.to_string()])
                .output()
                .unwrap()
        };
        let accepted = run(&head, &needs);
        assert!(accepted.status.success(), "{event}: {accepted:?}");
        assert!(
            !run(&registered, &needs).status.success(),
            "{event}: wrong head"
        );
        needs["select"]["outputs"]["docs-only-head"] = json!(registered);
        assert!(
            !run(&registered, &needs).status.success(),
            "{event}: registered input"
        );
        needs["select"]["outputs"]["docs-only-head"] = json!(head);
        needs["changelog-docs"]["result"] = json!("skipped");
        assert!(
            !run(&head, &needs).status.success(),
            "{event}: skipped guard"
        );
        needs["changelog-docs"]["result"] = json!("success");
        needs["select"]["outputs"]["pytest"] = json!("true");
        assert!(!run(&head, &needs).status.success(), "{event}: extra suite");
    }
}
