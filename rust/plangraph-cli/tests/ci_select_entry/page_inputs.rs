//! A page that a registered test reads is never docs only.
use super::{
    selection::{select, SUITES},
    write,
};
use serde_json::{json, Value};
use std::process::Command;

const ALWAYS: [&str; 4] = ["scrub", "file-size", "new-code-lang", "changelog-docs"];

/// Each changelog fragment that a database test reads selects that suite on its own, the gate is red
/// without it, and the docs-only claim is refused. A fragment no test reads keeps the docs-only route.
#[test]
fn ci_select_queue_runs_the_database_suite_for_each_registered_changelog_fragment() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    super::git(root, &["init", "-q"]);
    write(root, ".git/info/exclude", "selection.txt\n");
    let commit = |path: &str| {
        write(root, path, path);
        super::git(root, &["add", "."]);
        super::git(root, &["commit", "-qm", "change"]);
        let out = super::git_command(root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let mut base = commit("README.md");
    for (fragment, read) in [
        ("changelog.d/KEEPER-MERGED-OPEN-RECONCILE-1.md", true),
        ("changelog.d/SEAT-VERDICT-TO-KEEPER-r2.md", true),
        ("changelog.d/NO-TEST-READS-THIS.md", false),
    ] {
        let head = commit(fragment);
        let gate = |needs: &Value| {
            Command::new(env!("CARGO_BIN_EXE_plangraph"))
                .current_dir(root)
                .args(["ci", "gate", "--event", "merge_group"])
                .args(["--base", &base, "--head", &head])
                .args(["--needs", &needs.to_string()])
                .output()
                .unwrap()
        };
        let mut docs_only = json!({"select": {"result": "success",
            "outputs": {"base": base, "docs-only-head": head}}});
        for job in ALWAYS {
            docs_only[job] = json!({"result": "success"});
        }
        let claimed = gate(&docs_only);
        assert_eq!(claimed.status.success(), !read, "{fragment} {claimed:?}");
        if !read {
            base = head;
            continue;
        }
        let outputs = select(
            root,
            &["--event", "merge_group", "--base", &base, "--head", &head],
        );
        assert_eq!(outputs["pytest-postgres"], "true", "{fragment}");
        let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
        for job in SUITES.into_iter().chain(ALWAYS).chain([
            "rust-test",
            "postgres-fixtures",
            "rust-postgres",
        ]) {
            needs[job] = json!({"result": "success"});
        }
        let passed = gate(&needs);
        assert!(passed.status.success(), "{fragment} {passed:?}");
        needs["pytest-postgres"] = json!({"result": "skipped"});
        for (offered, message) in [
            ("true", "pytest-postgres: skipped"),
            ("false", "pytest-postgres must be true"),
        ] {
            needs["select"]["outputs"]["pytest-postgres"] = json!(offered);
            let refused = gate(&needs);
            assert!(!refused.status.success(), "{fragment} {refused:?}");
            assert!(
                String::from_utf8_lossy(&refused.stderr).contains(message),
                "{fragment} {refused:?}"
            );
        }
        base = head;
    }
}
