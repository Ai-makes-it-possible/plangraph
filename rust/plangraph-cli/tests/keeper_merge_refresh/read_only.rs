use super::{git, policy};
use serde_json::{json, Value};
#[cfg(unix)]
use std::process::Command;

#[test]
fn lane_ancestry_checks_multiple_branch_tips_in_one_repository_read() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-qb", "lane/open"]);
    git(repo, &["commit", "--allow-empty", "-qm", "open lane"]);
    let open = git(repo, &["rev-parse", "HEAD"]);
    let missing = "0123456789012345678901234567890123456789";
    let report = policy(
        "batch-lane-ancestry",
        json!({ "repo": repo, "target": base, "tips": [base, open, missing] }),
    );
    assert!(report.status.success(), "{report:?}");
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["repository_opens"], 1);
    assert_eq!(report["git_processes"], 0);
    assert_eq!(report["codes"], json!({ &base: 0, &open: 1 }));
}

#[cfg(unix)]
#[test]
fn dry_refresh_accepts_a_config_path_and_names_an_unavailable_store() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing.json");
    let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "keeper-policy",
            "merge-refresh",
            "--dry-run",
            "--project",
            "demo",
            "--store",
        ])
        .arg(missing)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("cannot read Keeper config"),
        "{result:?}"
    );
}
