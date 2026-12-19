//! Exercise the workflow's selector and gate for GitHub merge groups.
use super::{json, step_named, steps, workflow, Value};
use std::collections::BTreeMap;
use std::process::Command;

const SUITES: [&str; 6] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
];
const TIER_OUTPUTS: [(&str, &str); 5] = [
    ("full", "SELECT_FULL"),
    ("affected", "SELECT_AFFECTED"),
    ("tested", "SELECT_TESTED"),
    ("duplicate", "SELECT_DUPLICATE"),
    ("rust-packages", "SELECT_RUST_PACKAGES"),
];

/// Replay the workflow with the real CLI and a token-free Cargo shim.
#[test]
fn only_the_queue_forces_full_selection() {
    let workflow = workflow();
    let selector = steps(&workflow["jobs"]["select"])
        .into_iter()
        .find(|step| step["id"] == "sel")
        .unwrap()["run"]
        .as_str()
        .unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let output = fixture.path().join("github-output");
    let shim = r#"
        env() {
          [[ "$1 $2 $3" = "-u GH_TOKEN cargo" ]] || return 22
          shift 3
          while [[ $# -gt 0 && "$1" != -- ]]; do shift; done
          shift
          command env -u GH_TOKEN "$POLICY" "$@"
        }
    "#;
    for (event, head_ref, full) in [
        ("merge_group", "queue/fixture", "true"),
        ("pull_request", "feature/fixture", "false"),
        ("pull_request", "land/train-fixture", "true"),
        ("workflow_dispatch", "batch/fixture", "true"),
        ("workflow_dispatch", "main", "false"),
        ("push", "main", "false"),
    ] {
        let script = selector
            .replace("${{ github.event_name }}", event)
            .replace("${{ github.repository }}", "owner/repo")
            .replace("${{ github.sha }}", "head");
        std::fs::write(&output, "").unwrap();
        let result = Command::new("bash")
            .args(["-e", "-o", "pipefail", "-c", &format!("{shim}\n{script}")])
            .current_dir(fixture.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("POLICY", env!("CARGO_BIN_EXE_plangraph"))
            .env("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph"))
            .env("GITHUB_OUTPUT", &output)
            .env("BASE_SHA", "base")
            .env("HEAD_SHA", "head")
            .env("PR_BASE_REF", "main")
            .env("PR_HEAD_REF", head_ref)
            .env("PR_LABELS", "[]")
            .env("PR_ACTION", "synchronize")
            .env("REUSE_FULL", "false")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{event} {head_ref}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let recorded = std::fs::read_to_string(&output).unwrap();
        let outputs: BTreeMap<_, _> = recorded
            .lines()
            .map(|line| line.split_once('=').unwrap())
            .collect();
        assert_eq!(outputs["base"], "base", "{event}");
        assert_eq!(outputs["full"], full, "{event} {head_ref}: {recorded}");
        if event == "merge_group" {
            for suite in SUITES {
                assert_eq!(outputs[suite], "true", "{suite}: {recorded}");
            }
            for (output, _) in TIER_OUTPUTS.into_iter().skip(1) {
                assert!(!outputs.contains_key(output), "{recorded}");
            }
        }
    }
}

/// A successful affected rollup cannot satisfy a queue's required gate.
#[test]
fn queue_gate_requires_fresh_full_coverage() {
    let workflow = workflow();
    let gate = step_named(&workflow["jobs"]["ci-gate"], "Gate").unwrap();
    let mut full = json!({"full": "true"});
    let mut affected = json!({"full": "false", "affected": "true"});
    for suite in SUITES {
        full[suite] = json!("true");
        affected[suite] = json!("false");
    }
    affected["pytest"] = json!("true");
    let mut missing_tier = affected.clone();
    missing_tier.as_object_mut().unwrap().remove("full");

    let mut cases = vec![
        ("pull_request", affected.clone(), true),
        ("merge_group", affected, false),
        ("merge_group", missing_tier, false),
        ("merge_group", full.clone(), true),
    ];
    for (output, value) in [
        ("affected", "true"),
        ("tested", "true"),
        ("duplicate", "success"),
        ("rust-packages", "pg-spawnd"),
    ] {
        let mut inconsistent = full.clone();
        inconsistent[output] = json!(value);
        cases.push(("merge_group", inconsistent, false));
    }
    for (event, outputs, succeeds) in cases {
        let result = run_gate(gate, event, &outputs, "success");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            result.status.success(),
            succeeds,
            "{event} {outputs}: {stderr}"
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("ci-gate: ok"));
        if !succeeds {
            assert!(stderr.contains("Wrong CI tier for merge_group"), "{stderr}");
        }
    }
    let result = run_gate(gate, "merge_group", &full, "skipped");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("rust-test: skipped"));
    for (output, variable) in TIER_OUTPUTS {
        assert_eq!(
            gate["env"][variable],
            format!("${{{{ needs.select.outputs.{output} }}}}")
        );
    }
}

/// Run the gate step against the local policy binary as the comparison-base stand-in.
fn run_gate(gate: &Value, event: &str, outputs: &Value, archive: &str) -> std::process::Output {
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for job in ["scrub", "file-size", "new-code-lang", "changelog-docs"]
        .into_iter()
        .chain(SUITES.into_iter().filter(|&job| outputs[job] == "true"))
    {
        needs[job] = json!({"result": "success"});
    }
    needs["rust-test"] = json!({"result": archive});
    let mut command = Command::new("bash");
    command
        .args(["-c", gate["run"].as_str().unwrap()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph"))
        .env("EVENT", event)
        .env("PR_BASE_REF", "main")
        .env("PR_HEAD_REF", "feature/fixture")
        .env("PR_LABELS", "[]")
        .env("NEEDS_JSON", needs.to_string());
    for (output, variable) in TIER_OUTPUTS {
        command.env(variable, outputs[output].as_str().unwrap_or(""));
    }
    command.output().unwrap()
}
