use std::{path::Path, process::Command};

/// Write fixture commits without relying on the caller's Git identity.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// Both trailer types must name keys from the local snapshot or CI export.
#[test]
fn commit_gate_names_unknown_keys_and_accepts_known_keys_from_both_sources() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    let snapshot = repo.join("snapshot.json");
    std::fs::write(&snapshot, r#"{"items":[{"key":"demo:KNOWN"}]}"#).unwrap();
    let check = |head: &str, exported: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-policy"));
        command
            .current_dir(repo)
            .args(["--known-plan-item-keys", &base, head])
            .env_remove("PLANGRAPH_KEEPER_SNAPSHOT")
            .env_remove("PLANGRAPH_KEEPER_KEYS");
        if exported {
            command.env("PLANGRAPH_KEEPER_KEYS", "demo:KNOWN\n");
        } else {
            command.env("PLANGRAPH_KEEPER_SNAPSHOT", &snapshot);
        }
        command.output().unwrap()
    };
    git(
        repo,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "known\n\nPlan-Item: demo:KNOWN\nPlan-Item-Part: demo:KNOWN",
        ],
    );
    let known = git(repo, &["rev-parse", "HEAD"]);
    git(
        repo,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "unknown\n\nPlan-Item: demo:MISSING\nPlan-Item-Part: demo:UNLISTED",
        ],
    );
    let unknown = git(repo, &["rev-parse", "HEAD"]);
    for exported in [false, true] {
        let result = check(&known, exported);
        assert!(result.status.success(), "{result:?}");
        let result = check(&unknown, exported);
        let diagnostics = String::from_utf8(result.stdout).unwrap();
        assert!(!result.status.success());
        assert!(
            diagnostics.contains(&format!(
                "{unknown}: Plan-Item: unknown keeper key demo:MISSING"
            )),
            "{diagnostics}"
        );
        assert!(
            diagnostics.contains(&format!(
                "{unknown}: Plan-Item-Part: unknown keeper key demo:UNLISTED"
            )),
            "{diagnostics}"
        );
    }
}

/// The CI trailer check builds its verifier from the trusted base tree.
#[test]
fn round_two_ci_compiles_keeper_checker_from_base_snapshot() {
    let workflow = include_str!("../../../.github/workflows/tests.yml");
    let step = workflow
        .split("Commit trailers (base-pinned checker)")
        .nth(1)
        .unwrap()
        .split("Require MIGRATION")
        .next()
        .unwrap();
    assert!(step.contains("git archive \"$BASE\""));
    assert!(step.contains("cd \"$checker\""));
    assert!(step.contains("\"$checker/rust/target/debug/pg-policy\" --known-plan-item-keys"));
}
