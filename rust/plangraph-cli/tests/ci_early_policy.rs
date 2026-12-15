//! Check policy job placement against the hosted workflow.

use saphyr::{LoadableYamlNode, Yaml};

/// Locate a named policy step in its job.
fn step<'a, 'input>(job: &'a Yaml<'input>, name: &str) -> &'a Yaml<'input> {
    job["steps"]
        .as_sequence()
        .expect("job steps")
        .iter()
        .find(|step| step.as_mapping_get("name").and_then(Yaml::as_str) == Some(name))
        .unwrap_or_else(|| panic!("missing step {name}"))
}

/// The required gate waits on early policy and checks its result even after a failed suite.
#[test]
fn test_workflow_commit_trailers_step_runs_always_on_pull_request() {
    let docs = Yaml::load_from_str(include_str!("../../../.github/workflows/tests.yml")).unwrap();
    let jobs = &docs[0]["jobs"];
    let early = &jobs["early-policy"];
    assert_eq!(early["needs"].as_str(), Some("select"));
    assert!(early["if"]
        .as_str()
        .unwrap()
        .contains("needs.select.result != 'skipped'"));
    let trailer = step(early, "Commit trailers (base-pinned checker)");
    let condition = trailer["if"].as_str().unwrap();
    assert!(condition.contains("pull_request") && condition.contains("push"));
    let gate = &jobs["ci-gate"];
    assert!(gate["needs"]
        .as_sequence()
        .unwrap()
        .iter()
        .any(|need| need.as_str() == Some("early-policy")));
    let verdict = step(gate, "Gate (early policy)");
    assert!(verdict["if"].as_str().unwrap().contains("always()"));
    assert_eq!(
        verdict["env"]["EARLY"].as_str(),
        Some("${{ needs.early-policy.result }}")
    );
    let metadata = step(gate, "Commit trailers");
    let metadata_condition = metadata["if"].as_str().unwrap();
    assert!(metadata_condition.contains("needs.select.result == 'skipped'"));
    assert!(metadata_condition.contains("github.event.action == 'edited'"));
    assert_eq!(metadata["run"], trailer["run"]);
    assert!(gate["steps"].as_sequence().unwrap().iter().all(|step| {
        !step
            .as_mapping_get("run")
            .and_then(Yaml::as_str)
            .is_some_and(|script| script.contains("require-migration"))
    }));
}

/// The early job still runs the checker read from the base revision on PRs and pushes.
#[test]
fn early_policy_reads_the_base_checker_on_pull_requests_and_pushes() {
    let docs = Yaml::load_from_str(include_str!("../../../.github/workflows/tests.yml")).unwrap();
    let workflow = &docs[0];
    let early = &workflow["jobs"]["early-policy"];
    let run = step(early, "Commit trailers (base-pinned checker)")["run"]
        .as_str()
        .unwrap();
    assert!(run.contains("git show \"$BASE:tools/ci_commit_gate.py\""));
    assert!(run.contains("python3 \"$RUNNER_TEMP/ci_commit_gate_base.py\""));
    assert!(!run.contains("python3 tools/ci_commit_gate.py"));
    assert!(workflow["on"]["push"].as_mapping().is_some());
    assert!(
        step(early, "Require MIGRATION on a keeper schema rise")["run"]
            .as_str()
            .unwrap()
            .contains("land-train require-migration")
    );
}
