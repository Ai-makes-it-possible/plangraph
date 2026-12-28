//! Exercise the Keeper policy commands through the binary used by the daemon.
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

#[cfg(unix)]
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

/// Send the same JSON facts the Keeper passes to its policy binary.
fn policy(action: &str, input: Value) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["keeper-policy", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(command.stdin.take().unwrap(), "{input}").unwrap();
    command.wait_with_output().unwrap()
}

/// Run fixture-only Git against a temporary local repository.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Create a local remote and an empty mirror so every successful fetch advances the ref.
fn remote_and_mirror(root: &Path) -> (PathBuf, PathBuf) {
    let source = root.join("source");
    let mirror = root.join("mirror");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&mirror).unwrap();
    git(&source, &["init", "-qb", "main"]);
    git(&source, &["commit", "--allow-empty", "-qm", "delivery"]);
    git(&mirror, &["init", "-qb", "main"]);
    git(
        &mirror,
        &["remote", "add", "origin", source.to_str().unwrap()],
    );
    (source, mirror)
}

#[test]
fn keeper_merge_scope_reads_seven_merges_including_side_commits() {
    let repo = tempfile::tempdir().unwrap();
    let repo = repo.path();
    git(repo, &["init", "-qb", "main"]);
    git(
        repo,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "old work",
            "-m",
            "Plan-Item: demo:BACKLOG",
        ],
    );
    let cursor = git(repo, &["rev-parse", "HEAD"]);
    let mut reverted = String::new();
    for (number, message) in [
        "Plan-Item: demo:A",
        "Plan-Item: demo:B",
        "Plan-Item: demo:A",
        "Plan-Item: demo:CANCELLED",
        "Plan-Item-Part: demo:PARTIAL",
        "Plan-Item: D",
        "Plan-Item: demo:BODY\n\nthis is not a trailer paragraph",
    ]
    .into_iter()
    .enumerate()
    {
        let branch = format!("part-{number}");
        git(repo, &["checkout", "-qb", &branch]);
        git(
            repo,
            &["commit", "--allow-empty", "-qm", "delivery", "-m", message],
        );
        git(repo, &["checkout", "-q", "main"]);
        git(
            repo,
            &[
                "merge",
                "--no-ff",
                "-qm",
                &format!(
                    "Merge (#{})\n\nPlan-Item: demo:MERGE-BODY\n\nDelivery explanation.",
                    number + 1
                ),
                &branch,
            ],
        );
        if number == 3 {
            reverted = git(repo, &["rev-parse", "HEAD"]);
        }
    }
    git(
        repo,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "Revert delivery",
            "-m",
            &format!("This reverts commit {reverted}."),
        ],
    );
    let run = |reference: &str| {
        policy(
            "merge-scope",
            json!({
                "repo": repo, "reference": reference, "cursor": cursor, "project": "demo",
                "active_keys": ["demo:A", "demo:B", "demo:D", "demo:CANCELLED", "demo:BODY",
                                "demo:MERGE-BODY", "demo:PARTIAL", "demo:BACKLOG", "demo:DELAYED"],
                "unresolved": ["demo:DELAYED", "demo:CLOSED"],
            }),
        )
    };
    let output = run("main");
    assert!(output.status.success(), "{output:?}");
    let output: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["cursor"], cursor);
    assert_eq!(output["tip"], git(repo, &["rev-parse", "HEAD"]));
    assert_eq!(
        output["keys"],
        json!([
            "demo:A",
            "demo:B",
            "demo:D",
            "demo:DELAYED",
            "demo:MERGE-BODY"
        ])
    );
    git(repo, &["checkout", "-q", "--orphan", "rewritten"]);
    git(
        repo,
        &["commit", "--allow-empty", "-qm", "rewritten history"],
    );
    assert!(!run("rewritten").status.success());
}

/// Prune the old origin tracking ref before fetching a branch below its name.
#[test]
fn merge_refresh_prunes_a_replaced_origin_branch() {
    let root = tempfile::tempdir().unwrap();
    let (source, mirror) = remote_and_mirror(root.path());
    let main = git(&source, &["rev-parse", "main"]);
    git(&source, &["branch", "topic"]);
    git(&mirror, &["fetch", "origin"]);
    git(&mirror, &["config", "remote.origin.prune", "false"]);
    git(&mirror, &["config", "fetch.pruneTags", "true"]);
    git(
        &mirror,
        &[
            "config",
            "--add",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/peer/*",
        ],
    );
    let retained = [
        "refs/heads/topic",
        "refs/remotes/peer/topic",
        "refs/tags/topic",
    ];
    for reference in retained {
        git(&mirror, &["update-ref", reference, &main]);
    }
    git(&source, &["branch", "-D", "topic"]);
    git(&source, &["branch", "topic/fix"]);

    let output = policy(
        "refresh-merged-default-ref",
        json!({"projects": ["demo"], "repo": mirror, "reference": "origin/main",
               "git": "git", "timeout": 5}),
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        git(
            &mirror,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/remotes/origin/topic"
            ]
        ),
        "refs/remotes/origin/topic/fix"
    );
    for reference in retained {
        assert_eq!(git(&mirror, &["rev-parse", reference]), main);
    }
}

/// An unreadable remote has its own diagnostic, and a healthy one still advances.
#[test]
fn merge_refresh_records_the_failed_fetch_and_advances_a_healthy_ref() {
    let root = tempfile::tempdir().unwrap();
    let (source, mirror) = remote_and_mirror(root.path());
    let refresh = |projects: &[&str], reference: &str| {
        policy(
            "refresh-merged-default-ref",
            json!({
                "projects": projects, "repo": mirror, "reference": reference,
                "git": "git", "timeout": 5,
            }),
        )
    };
    let failed = refresh(&["unavailable", "alias"], "origin/absent");
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    let diagnostics: Vec<Value> = String::from_utf8(failed.stderr)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(diagnostics.len(), 2);
    for (diagnostic, project) in diagnostics.iter().zip(["unavailable", "alias"]) {
        assert_eq!(diagnostic["project"], project);
        assert_eq!(diagnostic["rc"], 128);
        assert!(diagnostic["stderr"]
            .as_str()
            .unwrap()
            .contains("couldn't find remote ref"));
    }

    let healthy = refresh(&["healthy"], "origin/main");
    assert!(healthy.status.success(), "{healthy:?}");
    assert_eq!(
        git(&mirror, &["rev-parse", "origin/main"]),
        git(&source, &["rev-parse", "main"])
    );
}

/// The failed project stays eligible for its own refusal, without blocking other projects.
#[test]
fn merge_refresh_excludes_only_failed_unrelated_fetches() {
    let select = |home, projects: &[&str]| {
        let result = policy(
            "close-scan-projects",
            json!({
                "home": home,
                "projects": projects,
                "scan_errors": {
                    "unavailable": "merged_default_ref_refresh_failed",
                    "exhausted": "merge_index_budget_exceeded",
                    "untrusted": "merge_index_stale",
                },
            }),
        );
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    assert_eq!(
        select(
            "healthy",
            &["healthy", "unavailable", "exhausted", "untrusted"]
        ),
        json!(["healthy", "untrusted"])
    );
    assert_eq!(
        select("unavailable", &["unavailable", "healthy", "untrusted"]),
        json!(["unavailable", "healthy", "untrusted"])
    );
    assert_eq!(
        select("exhausted", &["exhausted", "healthy", "unavailable"]),
        json!(["exhausted", "healthy"])
    );
}

/// Local refs require no network process, and option-like refs fail before Git runs.
#[test]
fn merge_refresh_preserves_local_refs_and_rejects_invalid_remote_refs() {
    let root = tempfile::tempdir().unwrap();
    let refresh = |reference| {
        policy(
            "refresh-merged-default-ref",
            json!({
                "projects": ["demo"], "repo": root.path(), "reference": reference,
                "git": root.path().join("missing-git"), "timeout": 5,
            }),
        )
    };
    assert!(refresh("main").status.success());
    for reference in ["", "-origin/main", "origin/-main", "origin/main..other"] {
        let result = refresh(reference);
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let diagnostic: Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(diagnostic["stderr"], "invalid registered repository or ref");
    }
}

/// An expired generation cannot fetch, and a later generation with time left advances the ref.
#[test]
fn merge_refresh_fetches_after_the_shared_scan_deadline() {
    let root = tempfile::tempdir().unwrap();
    let (source, mirror) = remote_and_mirror(root.path());

    let refresh = |timeout| {
        policy(
            "refresh-merged-default-ref",
            json!({
                "projects": ["demo"], "repo": mirror, "reference": "origin/main",
                "git": "git", "timeout": timeout,
            }),
        )
    };
    let expired = refresh(0);
    assert_eq!(expired.status.code(), Some(1), "{expired:?}");
    assert!(!git_test_support::command(&mirror)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            "refs/remotes/origin/main"
        ])
        .status()
        .unwrap()
        .success());
    let diagnostic: Value = serde_json::from_slice(&expired.stderr).unwrap();
    assert_eq!(diagnostic["event"], "merged_default_ref_refresh_failed");
    assert_eq!(diagnostic["stderr"], "default-ref fetch deadline elapsed");
    assert_eq!(diagnostic["scan_remaining_ms"], 0);
    assert_eq!(diagnostic["fetch_budget_ms"], 0);
    assert_eq!(diagnostic["git_ms"], 0);

    let result = refresh(5);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        git(&mirror, &["rev-parse", "origin/main"]),
        git(&source, &["rev-parse", "main"])
    );
    let diagnostic: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(diagnostic["event"], "merged_default_ref_refreshed");
    assert_eq!(diagnostic["scan_remaining_ms"], 5_000);
    assert_eq!(diagnostic["fetch_budget_ms"], 5_000);
    assert!(diagnostic["git_ms"].is_u64());
    assert!(diagnostic["setup_ms"].is_u64());
}

/// The Git process must stop at the caller's shorter positive deadline.
#[cfg(unix)]
#[test]
fn merge_refresh_times_out_at_the_callers_remaining_budget() {
    let root = tempfile::tempdir().unwrap();
    let git = root.path().join("git");
    pg_worker_core::executable_test_support::write_executable(
        &git,
        "#!/bin/sh\nexec /bin/sleep 1\n",
    );
    let result = policy(
        "refresh-merged-default-ref",
        json!({
            "projects": ["demo"], "repo": root.path(), "reference": "origin/main",
            "git": git, "timeout": 0.05,
        }),
    );
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let diagnostic: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(diagnostic["stderr"], "default-ref fetch timed out");
    assert_eq!(diagnostic["fetch_budget_ms"], 50);
}

/// The scan must reach the repository refreshes when the optional ordering policy is unusable.
#[cfg(unix)]
#[test]
fn merge_refresh_keeps_scanning_when_ordering_policy_is_unusable() {
    let root = tempfile::tempdir().unwrap();
    let cases = [
        ("missing", None),
        ("old", Some("exit 2")),
        ("invalid", Some("printf 'not json'")),
        ("slow", Some("exec /bin/sleep 30")),
    ];
    let mut failures = Vec::new();
    for (case, stub) in cases {
        let binary = root.path().join(case);
        if let Some(stub) = stub {
            pg_worker_core::executable_test_support::write_executable(
                &binary,
                format!("#!/bin/sh\n{stub}\n"),
            );
        }
        let output = test_python::command()
            .env("PG_KEEPER_POLICY_BIN", &binary)
            .args(["-c", WARM_SCAN_FIXTURE])
            .output()
            .unwrap();
        let expected = json!({"attempted": ["a-peer", "plangraph", "z-peer"],
                              "indexed": ["plangraph", "z-peer"],
                              "errors": {"a-peer": "merged_default_ref_refresh_failed"}});
        if !output.status.success()
            || serde_json::from_slice::<Value>(&output.stdout).ok() != Some(expected)
        {
            failures.push(format!("{case}: {output:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(unix)]
const WARM_SCAN_FIXTURE: &str = r#"
import json
from types import SimpleNamespace
from unittest.mock import Mock, patch
from plangraph.keeper.store_runs import RunsMixin

adapter = SimpleNamespace(scan_projects=lambda: ["a-peer", "plangraph", "z-peer"])
store = SimpleNamespace(_adapter=lambda _: adapter, _snapshot_landing_decisions=Mock(),
    _refresh_merged_default_ref=Mock(side_effect=[False, True, True]), _warm_merge_candidates=Mock())
with patch("plangraph.keeper.store_runs.context_sources.work_index", return_value={"target": "fixture"}):
    RunsMixin.warm_merge_scan(store)
print(json.dumps(dict(attempted=[call.args[1] for call in store._refresh_merged_default_ref.call_args_list],
    indexed=list(store._warmed), errors=store._merge_scan_errors)))
"#;

/// The main repository goes first without changing which projects are registered.
#[test]
fn merge_refresh_prioritizes_plangraph_without_reordering_peers() {
    for (projects, expected) in [
        (
            json!(["aaa", "zzz", "plangraph", "bbb"]),
            json!(["plangraph", "aaa", "zzz", "bbb"]),
        ),
        (json!(["zzz", "aaa"]), json!(["zzz", "aaa"])),
        (json!([]), json!([])),
    ] {
        let result = policy("order-merge-refresh-projects", projects);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&result.stdout).unwrap(),
            expected
        );
    }
}

#[path = "keeper_merge_refresh/deploy_snapshot.rs"]
mod deploy_snapshot;

#[path = "keeper_merge_refresh/read_only.rs"]
mod read_only;

#[cfg(unix)]
#[path = "keeper_merge_refresh/deployment.rs"]
mod deployment;

#[cfg(unix)]
#[path = "keeper_merge_refresh/prerequisites.rs"]
mod prerequisites;
