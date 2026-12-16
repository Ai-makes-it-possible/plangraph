use super::*;
use pg_worker_core::git_test_support;
use serde_json::Value;

#[test]
fn resumed_push_checks_new_trailers_above_the_remote_destination() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--bare", "origin.git"]);
    git(root, &["clone", "-q", "origin.git", "writer"]);
    let cwd = root.join("writer");
    git(&cwd, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&cwd, &["rev-parse", "HEAD"]);
    let target = "refs/heads/lane/fixture";
    let tracking = "refs/remotes/origin/lane/fixture";
    let keys = ["demo:ASSIGNED".to_owned()];
    let commit = |key: &str| {
        git(
            &cwd,
            &[
                "commit",
                "--allow-empty",
                "-qm",
                &format!("fixture\n\nPlan-Item: {key}"),
            ],
        );
        git(&cwd, &["rev-parse", "HEAD"])
    };
    let check = |head: &str| {
        run_for_push_with(
            &Gate {
                cwd: &cwd,
                base: &base,
                head,
                keys: &keys,
                words: None,
            },
            Some(target),
            |program| {
                assert_eq!(program, "git");
                git_test_support::command(&cwd)
            },
            |_| Ok(None),
        )
    };

    let published = commit("demo:OTHER");
    assert!(check(&published)
        .unwrap_err()
        .contains("Plan-Item outside writer brief: demo:OTHER"));
    git(
        &cwd,
        &["push", "-q", "origin", &format!("{published}:{target}")],
    );
    git(&cwd, &["update-ref", tracking, &base]);

    let head = commit("demo:ASSIGNED");
    check(&head).unwrap();
    git(&cwd, &["push", "-q", "origin", &format!("{head}:{target}")]);
    assert_eq!(git(&root.join("origin.git"), &["rev-parse", target]), head);

    let wrong = commit("demo:NEW-OTHER");
    assert!(check(&wrong)
        .unwrap_err()
        .contains("Plan-Item outside writer brief: demo:NEW-OTHER"));
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_test_support::command(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().into()
}

#[test]
fn head_gate_rejects_plan_item_outside_brief_and_excludes_imported_upstream_commits() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    git(cwd, &["init", "-q"]);
    git(cwd, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(cwd, &["rev-parse", "HEAD"]);
    git(
        cwd,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "fixture\n\nPlan-Item: demo:OTHER",
        ],
    );
    let head = git(cwd, &["rev-parse", "HEAD"]);
    let keys = ["demo:ASSIGNED".to_owned()];
    let gate = Gate {
        cwd,
        base: &base,
        head: &head,
        keys: &keys,
        words: None,
    };
    assert!(run(&gate)
        .unwrap_err()
        .contains("Plan-Item outside writer brief: demo:OTHER"));
    git(cwd, &["update-ref", "refs/remotes/origin/main", &head]);
    assert!(run(&gate).is_ok());
}

#[test]
fn head_gate_cli_writes_record_and_returns_nonzero() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    git(cwd, &["init", "-q"]);
    git(cwd, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(cwd, &["rev-parse", "HEAD"]);
    git(
        cwd,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "fixture\n\nPlan-Item: demo:OTHER",
        ],
    );
    let head = git(cwd, &["rev-parse", "HEAD"]);
    let brief = cwd.join("brief");
    let record = cwd.join("record");
    std::fs::write(
        &brief,
        "# Items\n\n### demo:ASSIGNED | Fixture\nWhy: fixture\n",
    )
    .unwrap();
    let args = [
        "--worktree",
        cwd.to_str().unwrap(),
        "--base",
        &base,
        "--head",
        &head,
        "--brief",
        brief.to_str().unwrap(),
        "--record",
        record.to_str().unwrap(),
    ]
    .map(str::to_owned);
    let mut output = Vec::new();
    assert_eq!(execute(&args, &mut output).unwrap(), 1);
    let diagnostic: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        diagnostic,
        serde_json::from_slice::<Value>(&std::fs::read(record).unwrap()).unwrap()
    );
    assert_eq!(diagnostic["head"], head);
    assert_eq!(diagnostic["ok"], false);
}
