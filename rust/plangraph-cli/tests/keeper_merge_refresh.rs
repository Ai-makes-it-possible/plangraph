//! Exercise the Keeper policy commands through the binary used by the daemon.
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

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
    let select = |home, projects| {
        let result = policy(
            "close-scan-projects",
            json!({
                "home": home,
                "projects": projects,
                "scan_errors": {
                    "unavailable": "merged_default_ref_refresh_failed",
                    "untrusted": "merge_index_stale",
                },
            }),
        );
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    assert_eq!(
        select("healthy", ["healthy", "unavailable", "untrusted"]),
        json!(["healthy", "untrusted"])
    );
    assert_eq!(
        select("unavailable", ["unavailable", "healthy", "untrusted"]),
        json!(["unavailable", "healthy", "untrusted"])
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

/// A generation that spent its scan budget still gives the next fetch its own window.
#[test]
fn merge_refresh_fetches_after_the_shared_scan_deadline() {
    let root = tempfile::tempdir().unwrap();
    let (source, mirror) = remote_and_mirror(root.path());

    let result = policy(
        "refresh-merged-default-ref",
        json!({
            "projects": ["demo"], "repo": mirror, "reference": "origin/main",
            "git": "git", "timeout": 0,
        }),
    );
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        git(&mirror, &["rev-parse", "origin/main"]),
        git(&source, &["rev-parse", "main"])
    );
    let diagnostic: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(diagnostic["event"], "merged_default_ref_refreshed");
    assert_eq!(diagnostic["scan_remaining_ms"], 0);
    assert_eq!(diagnostic["fetch_budget_ms"], 20_000);
    assert!(diagnostic["git_ms"].is_u64());
    assert!(diagnostic["setup_ms"].is_u64());
}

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
