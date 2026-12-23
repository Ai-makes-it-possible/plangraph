//! The policy command refuses a catalog with undated or unprobed old limits.
use std::{fs, path::Path, process::Command};

fn git(root: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Run the policy command on a commit that holds this catalog.
fn policy(catalog: &str) -> (bool, String) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(root.join("tools/new_code_allowlist.txt"), "").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::create_dir(root.join("catalog")).unwrap();
    fs::write(root.join("catalog/ai-registry.json"), catalog).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "catalog"]);
    let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(root)
        .args(["--base", &base])
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

#[test]
fn catalog_limits_require_dates_and_viable_probe_sources() {
    let limit =
        |fields: &str| format!(r#"{{"providers":{{"p":{{"limits":{{"m":{{{fields}}}}}}}}}}}"#);
    for (fields, problem) in [
        (r#""rpm":1"#, "no measured_at"),
        (r#""rpm":1,"measured_at":"2026-01-01""#, "no measured_at"),
        (
            r#""rpm":1,"measured_at":"2999-01-01T00:00:00Z""#,
            "in the future",
        ),
        (
            r#""rpm":1,"measured_at":"2026-01-01T00:00:00Z""#,
            "no probe source",
        ),
        (
            r#""rpm":1,"measured_at":"2026-01-01T00:00:00Z","probe":"memory""#,
            "unknown probe source",
        ),
        (
            r#""tmp":1,"measured_at":"2026-01-01T00:00:00Z","probe":"vendor-console""#,
            "unknown key \"tmp\"",
        ),
    ] {
        let (passed, output) = policy(&limit(fields));
        assert!(!passed && output.contains(problem), "{fields}: {output}");
        assert!(output.contains("providers.p.limits.m"), "{output}");
    }
    let (passed, output) = policy(&limit(
        r#""rpm":1,"source":"seen 2026-01-01","measured_at":"2026-01-01T00:00:00Z","probe":"vendor-console""#,
    ));
    assert!(passed, "{output}");
    // The old bare concurrency number has no date.
    let (passed, output) =
        policy(r#"{"policy":{"free_concurrency":{"$comment":"x","opencode":1}}}"#);
    assert!(
        !passed && output.contains("free_concurrency.opencode"),
        "{output}"
    );
    // Dates stay out of every other value and key.
    let (passed, output) =
        policy(r#"{"models":{"m":{"display_name":"2026-01-01"}},"2026-01-02":1}"#);
    assert!(
        !passed
            && output.contains("dated value: models.m.display_name")
            && output.contains("dated key: 2026-01-02"),
        "{output}"
    );
}

#[test]
fn the_tracked_catalog_passes_and_holds_no_undated_concurrency_cap() {
    let text = include_str!("../../../catalog/ai-registry.json");
    let catalog: serde_json::Value = serde_json::from_str(text).unwrap();
    assert!(catalog["policy"].get("free_concurrency").is_none());
    let (passed, output) = policy(text);
    assert!(passed, "{output}");
}
