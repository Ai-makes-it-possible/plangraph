use super::{git, policy};
use serde_json::{json, Value};
#[cfg(unix)]
use std::process::Command;

#[test]
fn merge_scope_reads_large_commit_bodies_below_the_commit_limit() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    let cursor = git(repo, &["rev-parse", "HEAD"]);
    let message = format!(
        "delivery\n\n{}\n\nPlan-Item: demo:LONG\n",
        "word ".repeat(220_000)
    );
    std::fs::write(repo.join("message"), message).unwrap();
    git(repo, &["commit", "--allow-empty", "-qF", "message"]);
    let output = policy(
        "merge-scope",
        json!({
            "repo": repo, "reference": "main", "cursor": cursor, "active_keys": ["demo:LONG"],
        }),
    );
    assert!(output.status.success(), "{output:?}");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["keys"], json!(["demo:LONG"]));
}

#[test]
fn release_receipts_require_every_registered_host_when_the_host_line_is_prose() {
    let land = "a".repeat(40);
    let installed = "b".repeat(40);
    let prior = "c".repeat(40);
    let scope = |named: Value, latest: &str, ancestors: Value| {
        let output = policy(
            "host-sync-proof",
            json!({
                "named": named,
                "coverage": {
                    "one": [&installed, json!([land]), json!([])],
                    "two": [latest, ancestors, json!([])],
                },
                "landings": [land],
                "targets": [],
            }),
        );
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let prose = json!(["for", "the", "next", "rollout"]);
    assert!(scope(prose.clone(), &prior, json!([])).is_null());
    let ready = scope(prose, &installed, json!([land]));
    assert_eq!(ready["hosts"], json!({"one":installed,"two":installed}));
    assert_eq!(ready["id"], format!("host-sync:{installed}"));
    assert_eq!(ready["landings"], json!([land]));
    assert_eq!(
        scope(json!(["one", "rollout"]), &prior, json!([]))["hosts"],
        json!({"one":installed})
    );
}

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
        "items": {"demo:A": {"description": "ordinary", "note": "Merge-Repo: demo"}, "demo:B": {"note": "Merge-Repo: demo #7"}},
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
    super::test_python::copy_command_env(&python, &mut result);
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

/// Both launchers refuse a different Python minor before loading its library.
#[cfg(unix)]
#[test]
fn keeper_launchers_refuse_mismatched_python_before_loading_its_library() {
    use pg_worker_core::executable_test_support::write_executable;
    use std::ffi::CStr;

    let root = tempfile::tempdir().unwrap();
    let config = fixture_config(root.path());
    let python = root.path().join("fixture-python");
    // Eager initialization of the linked runtime would fail with this Python home.
    let python_home = root.path().join("missing-python-home");
    // The fixture supplies a version and intentionally has no loadable library.
    write_executable(
        &python,
        "#!/bin/sh\n[ \"$*\" = '-m sysconfig' ] || exit 2\nprintf '%s\\n' \"py_version_short = '3.99'\" \"LIBDIR = '.'\" \"INSTSONAME = 'fixture-must-not-load.so'\"\n",
    );
    // Py_GetVersion reads the linked runtime's version without initializing it.
    let linked = unsafe { CStr::from_ptr(pyo3::ffi::Py_GetVersion()) }
        .to_str()
        .unwrap()
        .split('.')
        .take(2)
        .collect::<Vec<_>>()
        .join(".");
    let expected = format!("python_version_mismatch linked={linked} keeper=3.99");

    let serve = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["keeper-policy", "serve-merge-refresh", "--config"])
        .arg(&config)
        .arg("--cursor-state")
        .arg(root.path().join("cursor.json"))
        .env("PG_KEEPER_PYTHON", &python)
        .env("PYTHONHOME", &python_home)
        .current_dir(root.path())
        .output()
        .unwrap();
    let preview = preview_with_fixture(&config)
        .arg("--python")
        .arg(&python)
        .env("PYTHONHOME", &python_home)
        .current_dir(root.path())
        .output()
        .unwrap();
    for result in [serve, preview] {
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.lines().any(|line| line.ends_with(&expected)),
            "{stderr}"
        );
    }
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
fn dry_refresh_does_not_create_a_cursor_for_an_unsuccessful_pass() {
    let root = tempfile::tempdir().unwrap();
    let config = fixture_config(root.path());
    let path = root.path().join("cursor.json");
    let unseeded = preview_with_fixture(&config)
        .arg("--cursor-state")
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(unseeded.status.code(), Some(1), "{unseeded:?}");
    assert!(String::from_utf8_lossy(&unseeded.stderr).contains("explicit --since seed"));
    let seeded = preview_with_fixture(&config)
        .arg("--cursor-state")
        .arg(&path)
        .args(["--since", &"a".repeat(40)])
        .output()
        .unwrap();
    assert_eq!(seeded.status.code(), Some(1), "{seeded:?}");
    assert!(!path.exists());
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

#[cfg(unix)]
#[test]
fn forge_fixture_keeps_its_ssh_url_visible_to_text_scanners() {
    assert!(include_str!("read_only.rs").lines().any(|line| {
        let line = line.trim();
        line.starts_with("let remote = \"ssh://") && line.ends_with(".git\";")
    }));
}

#[cfg(unix)]
#[test]
fn merged_pr_batch_uses_one_forge_call_and_keeps_incomplete_associations_unknown() {
    use pg_worker_core::executable_test_support::write_executable;

    let workspace = tempfile::tempdir().unwrap();
    let gh = workspace.path().join("gh-fixture");
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let c = "c".repeat(40);
    let head = "d".repeat(40);
    let answer = json!({"data":{"repository":{"nameWithOwner":"example/demo","defaultBranchRef":{"name":"main"},
        "c0":{"oid":a,"associatedPullRequests":{"totalCount":1,"pageInfo":{"hasNextPage":false},"nodes":[{"number":7,"mergedAt":"2026-12-12T00:00:00Z","createdAt":"2026-12-11T00:00:00Z","timelineItems":{"nodes":[{"createdAt":"2026-12-11T01:00:00Z"}]},"mergeCommit":{"oid":a},"baseRefName":"main","baseRepository":{"nameWithOwner":"example/demo"},"headRefOid":head}]}},
        "c1":{"oid":b,"associatedPullRequests":{"totalCount":0,"pageInfo":{"hasNextPage":false},"nodes":[]}},
        "c2":{"oid":c,"associatedPullRequests":{"totalCount":20,"pageInfo":{"hasNextPage":true},"nodes":[]}}
    }}});
    write_executable(&gh, format!("#!/bin/sh\n[ \"$1\" = api ] && [ \"$2\" = graphql ] || exit 9\ncat <<'JSON'\n{answer}\nJSON\n"));
    let checkout = workspace.path().join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    git(&checkout, &["init", "-qb", "main"]);
    let remote = "ssh://git@github.com/example/demo.git";
    git(&checkout, &["remote", "add", "origin", remote]);
    for mode in ["example/demo", checkout.to_str().unwrap()] {
        let result = policy(
            "batch-merged-prs",
            json!({"project":"demo","target_ref":"origin/main",
            "adapter":"plangraph.keeper.evidence_ci.CIAdapter","mode":mode,"gh":gh,
            "commits":{"demo:A":[{"sha":a},{"sha":b},{"sha":c}],"demo:B":[{"sha":a}]},"keys":["demo:A","demo:B"]}),
        );
        assert!(result.status.success(), "{result:?}");
        let result: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(result["requests"], 1, "{mode}: {result}");
        assert_eq!(result["observations"][&a]["head"]["sha"], head);
        assert_eq!(result["observations"][&a]["number"], 7);
        // The review times the lookup also reads stay out of the keeper's record.
        for field in ["opened_at", "ready_at"] {
            assert!(result["observations"][&a].get(field).is_none(), "{field}");
        }
        assert_eq!(result["observations"].get(&b), Some(&Value::Null));
        assert!(result["observations"].get(&c).is_none());
    }
}
