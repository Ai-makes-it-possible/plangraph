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

#[test]
fn refresh_observations_return_the_repository_cache_entries_and_leave_named_proofs_to_keeper() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    std::fs::write(repo.join("delivery.md"), "delivery").unwrap();
    git(repo, &["add", "delivery.md"]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            "delivery\n\nPlan-Item: demo:A\nPlan-Item: demo:B",
        ],
    );
    let head = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["branch", "lane/a"]);
    let delivery = json!({"sha": head, "subject": "delivery"});
    let result = policy(
        "batch-refresh-observations",
        json!({
            "repo": repo, "project": "demo", "head": head,
            "adapter": "plangraph.keeper.evidence_git.GitAdapter", "adapter_fields": [],
            "history": {&head: [[], delivery]}, "trailed": {&head: ["demo:A", "demo:B"]},
            "commits": {"demo:A": [delivery], "demo:B": [delivery]}, "order": {&head: 0},
            "items": {"demo:A": {"description": "ordinary"}, "demo:B": {"note": "Merge-Repo: demo #7"}},
            "previous": []
        }),
    );
    assert!(result.status.success(), "{result:?}");
    let value: Value = serde_json::from_slice(&result.stdout).unwrap();
    let identity = [
        repo.to_str().unwrap(),
        "merge-base",
        "--is-ancestor",
        "--end-of-options",
        &head,
        &head,
    ]
    .join("\0");
    assert_eq!(value["ancestry"][identity], json!([0, ""]));
    assert_eq!(
        value["deployments"]["demo:A"]["changes"],
        json!([["A", "delivery.md"]])
    );
    assert!(value["deployments"].get("demo:B").is_none());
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

#[cfg(unix)]
fn preview_with_fixture(config: &std::path::Path) -> Command {
    let python = super::test_python::command();
    let mut result = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    result
        .args([
            "keeper-policy",
            "merge-refresh",
            "--dry-run",
            "--project",
            "demo",
            "--store",
        ])
        .arg(config)
        .env("PG_KEEPER_PYTHON", python.get_program())
        .env_remove("PG_DSN");
    for (key, value) in python.get_envs() {
        if let Some(value) = value {
            result.env(key, value);
        } else {
            result.env_remove(key);
        }
    }
    result
}

#[cfg(unix)]
fn fixture_config(root: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let config = root.join("keeper.json");
    std::fs::write(&config, "{}\n").unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
    config
}

#[cfg(unix)]
#[test]
fn dry_refresh_reports_the_swallowed_scan_exception_and_marks_budget_false() {
    let root = tempfile::tempdir().unwrap();
    let result = preview_with_fixture(&fixture_config(root.path()))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(
        stdout.contains("outcome=scan_error") && stdout.contains("within_budget=false"),
        "{result:?}"
    );
    assert!(
        stderr.contains("Traceback (most recent call last)"),
        "{result:?}"
    );
    assert!(
        stderr.contains("no DSN") || stderr.contains("backend needs psycopg"),
        "{result:?}"
    );
}

#[cfg(unix)]
#[test]
fn dry_refresh_reports_python_import_traceback() {
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("plangraph");
    std::fs::create_dir(&package).unwrap();
    std::fs::write(
        package.join("__init__.py"),
        "import keeper_preview_missing_fixture\n",
    )
    .unwrap();
    let result = preview_with_fixture(&fixture_config(root.path()))
        .arg("--python")
        .arg(super::test_python::command().get_program())
        .env(
            "PG_KEEPER_PYTHON",
            root.path().join("not-the-python-executable"),
        )
        .env("PYTHONPATH", root.path())
        .output()
        .unwrap();
    let reason = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(
        reason.contains("Traceback (most recent call last)"),
        "{reason}"
    );
    assert!(
        reason.contains("ModuleNotFoundError") && reason.contains("keeper_preview_missing_fixture"),
        "{reason}"
    );
}
