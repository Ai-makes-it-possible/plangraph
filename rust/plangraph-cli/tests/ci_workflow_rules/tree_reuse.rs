//! Exercise the workflow's base-pinned reuse decision and required gate.
use super::{steps, workflow};
use std::process::Command;

/// Reuse needs both a proof from the base policy and a passing archive check.
#[test]
fn exact_tree_reuse_or_full_ci() {
    let workflow = workflow();
    let selector = steps(&workflow["jobs"]["select"])
        .into_iter()
        .find(|step| step["id"] == "sel")
        .unwrap()["run"]
        .as_str()
        .unwrap()
        .replace("${{ github.event_name }}", "pull_request");
    let fixture = tempfile::tempdir().unwrap();
    std::fs::create_dir(fixture.path().join(".git")).unwrap();
    let output = fixture.path().join("output");
    let script = r#"
        fixture_policy() {
          [[ "$*" == 'ci reuse-full '* ]] || return 22
          echo evidence=fixture
          return "$PROOF_STATUS"
        }
        git() {
          [ "$*" = "show base:tests/test_workflow_archive.py" ] || return 23
        }
        python3() {
          [ "$*" = "-I .git/workflow_archive_reuse.py base" ] || return 24
          return "$ARCHIVE_STATUS"
        }
        env() {
          [[ "$*" == '-u GH_TOKEN cargo run '*'ci select --event pull_request '* ]] || return 25
          echo fresh=true >> "$GITHUB_OUTPUT"
        }
    "#;
    for (reuse, proof, archive, expected) in [
        ("true", "0", "0", "evidence=fixture"),
        ("true", "1", "0", "fresh=true"),
        ("true", "0", "1", "fresh=true"),
        ("false", "0", "0", "fresh=true"),
    ] {
        let result = Command::new("bash")
            .args(["-euo", "pipefail", "-c", &format!("{script}\n{selector}")])
            .current_dir(fixture.path())
            .env("CI_BASE_POLICY", "fixture_policy")
            .env("REUSE_FULL", reuse)
            .env("CI_FULL_DISPATCH_ACTOR_ID", "123")
            .env("PROOF_STATUS", proof)
            .env("ARCHIVE_STATUS", archive)
            .env("PR_ACTION", "synchronize")
            .env("BASE_SHA", "base")
            .env("HEAD_SHA", "head")
            .env("PR_BASE_REF", "main")
            .env("PR_HEAD_REF", "land/train-fixture")
            .env("PR_LABELS", r#"["ci-full"]"#)
            .env("GITHUB_REPOSITORY", "fixture/repo")
            .env("GITHUB_REPOSITORY_ID", "42")
            .env("GITHUB_RUN_ID", "43")
            .env("GITHUB_SHA", "fixture-merge")
            .env("GITHUB_WORKFLOW_SHA", "fixture-workflow")
            .env("GITHUB_OUTPUT", &output)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            format!("{expected}\nbase=base\n")
        );
        std::fs::remove_file(&output).unwrap();
    }
}

/// The gate passes event and pull request metadata to the base policy and honors its verdict.
#[test]
fn base_policy_controls_the_required_verdict() {
    let workflow = workflow();
    let gate = steps(&workflow["jobs"]["ci-gate"])
        .into_iter()
        .find(|step| step["name"] == "Gate")
        .unwrap()["run"]
        .as_str()
        .unwrap();
    let policy = r#"
        fixture_policy() {
          [ "$*" = "ci gate --needs fixture --event $EVENT --base-ref main --head-ref land/train-fixture --labels []" ] || return 23
          return "$GATE_STATUS"
        }
    "#;
    for event in ["pull_request", "merge_group", "workflow_dispatch", "push"] {
        for status in ["0", "1"] {
            let result = Command::new("bash")
                .args(["-euo", "pipefail", "-c", &format!("{policy}\n{gate}")])
                .env("EVENT", event)
                .env("CI_BASE_POLICY", "fixture_policy")
                .env("NEEDS_JSON", "fixture")
                .env("PR_BASE_REF", "main")
                .env("PR_HEAD_REF", "land/train-fixture")
                .env("PR_LABELS", "[]")
                .env("GATE_STATUS", status)
                .output()
                .unwrap();
            assert_eq!(
                result.status.code().unwrap().to_string(),
                status,
                "{event}: {result:?}"
            );
        }
    }
}
