use serde_json::{json, Value};

use super::{scope, verify, Coordinates, MATRIX, WORKFLOW};

/// Check exact PR parent order, merge tree, workflow blobs and base CI policy with real Git.
#[test]
fn ci_select_dispatch_scope_binds_the_git_objects() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let write = |path: &str, data| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    let tree = || {
        git(&["add", "."]);
        git(&["write-tree"])
    };
    let commit = |tree: &str, parents: &[&str]| {
        let mut argv = vec!["commit-tree", tree, "-m", "fixture"];
        argv.extend(parents.iter().flat_map(|parent| ["-p", *parent]));
        git(&argv)
    };
    git(&["init", "-q"]);
    write(WORKFLOW, "original workflow\n");
    write(MATRIX, "[hosted]\nrust = 'rust'\n");
    let base_tree = tree();
    let base = commit(&base_tree, &[]);
    write("src.txt", "part\n");
    let part_tree = tree();
    let head = commit(&part_tree, &[&base]);
    write(WORKFLOW, "different workflow\n");
    let other_workflow = commit(&tree(), &[&head]);
    write(WORKFLOW, "original workflow\n");
    write(MATRIX, "[hosted]\nother = 'other'\n");
    let changed_policy = commit(&tree(), &[&head]);
    let unrelated = commit(&part_tree, &[]);
    let check = |tree: &str, parents: &[&str], head: &str, workflow_sha: &str| {
        let merge = commit(tree, parents);
        git(&["checkout", "-q", "--detach", "-f", &merge]);
        scope(
            root,
            &Coordinates {
                repo: "example/project",
                repo_id: 2,
                actor_id: 3,
                run_id: 4,
                base: &base,
                head,
                merge: &merge,
                workflow_sha,
            },
        )
    };
    let (matrix, blob) = check(&part_tree, &[&base, &head], &head, &base).unwrap();
    assert_eq!(matrix["hosted"]["rust"].as_str(), Some("rust"));
    assert_eq!(blob, git(&["rev-parse", &format!("{base}:{WORKFLOW}")]));
    assert!(check(&part_tree, &[&head, &base], &head, &base)
        .unwrap_err()
        .contains("given base and head"));
    assert!(check(&base_tree, &[&base, &head], &head, &base)
        .unwrap_err()
        .contains("merge tree differs"));
    assert!(check(&part_tree, &[&base, &head], &head, &other_workflow)
        .unwrap_err()
        .contains("workflow blobs differ"));
    assert!(check(&part_tree, &[&base, &unrelated], &unrelated, &base)
        .unwrap_err()
        .contains("ancestry or CI policy"));
    let policy_tree = git(&["rev-parse", &format!("{changed_policy}^{{tree}}")]);
    assert!(check(
        &policy_tree,
        &[&base, &changed_policy],
        &changed_policy,
        &base
    )
    .unwrap_err()
    .contains("ancestry or CI policy"));
}

/// Verify the exact completed attempt instead of accepting nearby or partial evidence.
#[test]
fn ci_select_dispatch_proof_binds_to_the_exact_green_attempt() {
    let head = "a".repeat(40);
    let blob = "b".repeat(40);
    let coordinates = Coordinates {
        repo: "example/project",
        repo_id: 2,
        actor_id: 3,
        run_id: 30,
        base: "",
        head: &head,
        merge: "",
        workflow_sha: "",
    };
    let matrix = "[hosted]\nlinux = 'rust'\nci-gate = 'ci-gate'\n[self]\nlinux = 'rust'\nci-gate = 'ci-gate'\n[optional]\nwindows = 'rust-windows'"
        .parse().unwrap();
    let run = json!({
        "id": 31, "run_number": 9, "run_attempt": 2, "check_suite_id": 29, "workflow_id": 4,
        "event": "workflow_dispatch", "head_sha": head, "path": format!("{WORKFLOW}@refs/heads/example"),
        "status": "completed", "conclusion": "success", "repository": {"id": 2},
        "head_repository": {"id": 2}, "actor": {"id": 3}, "triggering_actor": {"id": 3},
    });
    let jobs: Vec<_> = [(41, "linux"), (42, "ci-gate")].into_iter().map(|(id, name)| json!({
        "id": id, "name": name, "run_id": 31, "head_sha": head, "status": "completed", "conclusion": "success",
    })).collect();
    let prove = |change: &str, replacement: Value| {
        let listings = std::cell::Cell::new(0);
        verify(&coordinates, &matrix, &blob, |endpoint| {
            let data = match endpoint {
                "actions/workflows/tests.yml" => json!({
                    "id": 4, "state": "active", "path": WORKFLOW,
                }),
                "actions/runs/31/attempts/2" => {
                    if change == "attempt" {
                        replacement.clone()
                    } else {
                        run.clone()
                    }
                }
                "actions/runs/31/attempts/2/jobs?per_page=100" => {
                    if change == "jobs" {
                        replacement.clone()
                    } else {
                        json!({"total_count": 2, "jobs": jobs})
                    }
                }
                _ if endpoint.starts_with("contents/") => {
                    if change == "blob" {
                        replacement.clone()
                    } else {
                        json!({"path": WORKFLOW, "type": "file", "sha": blob})
                    }
                }
                _ if endpoint.starts_with("actions/workflows/4/runs?") => {
                    listings.set(listings.get() + 1);
                    if change == "latest" || (change == "race" && listings.get() > 1) {
                        replacement.clone()
                    } else {
                        json!({"total_count": 1, "workflow_runs": [run]})
                    }
                }
                _ => panic!("unexpected API endpoint {endpoint}"),
            };
            Ok(data)
        })
    };
    assert_eq!(
        prove("", Value::Null).unwrap(),
        format!("31 attempt 2 workflow {blob}")
    );
    let mut with_optional = jobs.clone();
    with_optional.push(json!({
        "id": 43, "name": "windows", "run_id": 31, "head_sha": head,
        "status": "completed", "conclusion": "skipped",
    }));
    assert_eq!(
        prove("jobs", json!({"total_count": 3, "jobs": with_optional})).unwrap(),
        format!("31 attempt 2 workflow {blob}")
    );
    assert!(prove(
        "blob",
        json!({"path": WORKFLOW, "type": "file", "sha": head})
    )
    .is_err());
    assert!(
        prove("latest", json!({"total_count": 1, "workflow_runs": []}))
            .unwrap_err()
            .contains("incomplete")
    );
    assert!(prove(
        "latest",
        json!({"total_count": 2, "workflow_runs": [run, run]})
    )
    .unwrap_err()
    .contains("latest dispatch"));
    assert!(prove("jobs", json!({"total_count": 1, "jobs": [jobs[0]]}))
        .unwrap_err()
        .contains("complete full-suite"));
    for (field, value) in [
        ("run_id", json!(32)),
        ("run_attempt", json!(3)),
        ("status", json!("in_progress")),
        ("conclusion", json!("failure")),
        ("head_sha", json!(blob)),
    ] {
        let mut changed = jobs.clone();
        changed[0][field] = value;
        assert!(
            prove("jobs", json!({"total_count": 2, "jobs": changed}))
                .unwrap_err()
                .contains("successful completed attempt"),
            "{field}"
        );
    }
    for (field, value) in [
        ("id", json!(30)),
        ("workflow_id", json!(5)),
        ("event", json!("pull_request")),
        ("status", json!("in_progress")),
        ("conclusion", json!("failure")),
        ("head_sha", json!(blob)),
        ("triggering_actor", json!({"id": 7})),
        ("head_repository", json!({"id": 7})),
    ] {
        let mut wrong = run.clone();
        wrong[field] = value;
        assert!(
            prove(
                "latest",
                json!({"total_count": 1, "workflow_runs": [wrong]})
            )
            .unwrap_err()
            .contains("outside the trusted scope"),
            "{field}"
        );
    }
    let mut next_attempt = run.clone();
    next_attempt["run_attempt"] = json!(3);
    assert!(prove("attempt", next_attempt.clone())
        .unwrap_err()
        .contains("exact dispatch attempt"));
    assert!(prove(
        "race",
        json!({"total_count": 1, "workflow_runs": [next_attempt]})
    )
    .unwrap_err()
    .contains("changed while verifying"));
}
