//! Exercise the workflow's exact-tree reuse, merge-group selection, and required gate.
use super::{json, step_named, steps, workflow, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

#[path = "../../../test_support/ci_workflow_selection.rs"]
pub(super) mod selector_replay;
use selector_replay::SUITES;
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
    let source =
        std::fs::read_to_string(super::root().join(".github/workflows/tests.yml")).unwrap();
    let selector = selector_replay::selector(&source);
    let cli = Path::new(env!("CARGO_BIN_EXE_plangraph"));
    for (event, head_ref, full) in [
        ("merge_group", "queue/fixture", "true"),
        ("pull_request", "feature/fixture", "false"),
        ("pull_request", "land/train-fixture", "true"),
        ("workflow_dispatch", "batch/fixture", "true"),
        ("workflow_dispatch", "main", "false"),
        ("push", "main", "false"),
    ] {
        let outputs = selector_replay::replay(&selector, cli, event, head_ref);
        assert_eq!(outputs["full"], full, "{event} {head_ref}: {outputs:?}");
        if event == "merge_group" {
            selector_replay::assert_fresh_full(&outputs);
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
        let result = run_gate(
            gate,
            event,
            "feature/fixture",
            &outputs,
            "success",
            env!("CARGO_BIN_EXE_plangraph"),
        );
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            result.status.success(),
            succeeds,
            "{event} {outputs}: {stderr}"
        );
        if outputs["tested"] == "true" || outputs["duplicate"] == "success" {
            assert!(stderr.contains("merge group cannot reuse"), "{stderr}");
        } else {
            assert!(String::from_utf8_lossy(&result.stdout).contains("ci-gate: ok"));
        }
        if !succeeds && outputs["tested"] != "true" && outputs["duplicate"] != "success" {
            assert!(stderr.contains("Wrong CI tier for merge_group"), "{stderr}");
        }
    }
    let result = run_gate(
        gate,
        "merge_group",
        "feature/fixture",
        &full,
        "skipped",
        env!("CARGO_BIN_EXE_plangraph"),
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("rust-test: skipped"));
    for (output, variable) in TIER_OUTPUTS {
        assert_eq!(
            gate["env"][variable],
            format!("${{{{ needs.select.outputs.{output} }}}}")
        );
    }
}

/// Older base policy can pass reuse, so the workflow must still check both reuse outputs.
#[test]
fn queue_gate_rejects_reuse_with_an_older_base_policy() {
    let workflow = workflow();
    let gate = step_named(&workflow["jobs"]["ci-gate"], "Gate").unwrap();
    for (key, value) in [("tested", "true"), ("duplicate", "success")] {
        let mut outputs = json!({"full": "true", "pytest": "true"});
        let fresh = run_gate(
            gate,
            "merge_group",
            "feature/fixture",
            &outputs,
            "success",
            "true",
        );
        assert!(fresh.status.success(), "{fresh:?}");
        outputs[key] = json!(value);
        let reused = run_gate(
            gate,
            "merge_group",
            "feature/fixture",
            &outputs,
            "success",
            "true",
        );
        assert!(!reused.status.success(), "{reused:?}");
        let stderr = String::from_utf8_lossy(&reused.stderr);
        assert!(stderr.contains("Wrong CI tier for merge_group"), "{stderr}");
        assert!(stderr.contains(&format!("{key}={value}")), "{stderr}");
    }
}

/// Replay the gate step with the supplied comparison-base policy command.
fn run_gate(
    gate: &Value,
    event: &str,
    head_ref: &str,
    outputs: &Value,
    archive: &str,
    policy: &str,
) -> std::process::Output {
    let mut outputs = outputs.clone();
    if outputs["base"].is_null() {
        outputs["base"] = json!("base");
    }
    if outputs["tree-guard-mode"].is_null() {
        outputs["tree-guard-mode"] =
            json!(if event == "merge_group" || outputs["affected"] == "true" {
                "required"
            } else {
                "off"
            });
    }
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for job in ["scrub", "file-size", "new-code-lang", "changelog-docs"]
        .into_iter()
        .chain(SUITES.into_iter().filter(|&job| outputs[job] == "true"))
    {
        needs[job] = json!({"result": "success"});
    }
    needs["rust-test"] = json!({"result": archive});
    if outputs["pytest-postgres"] == "true" {
        needs["postgres-fixtures"] = json!({"result": "success"});
    }
    let mut command = Command::new("bash");
    command
        .args(["-c", gate["run"].as_str().unwrap()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CI_BASE_POLICY", policy)
        .env("EVENT", event)
        .env("PR_BASE_REF", "main")
        .env("PR_HEAD_REF", head_ref)
        .env("PR_LABELS", "[]")
        .env("BASE_SHA", "base")
        .env("SELECT_BASE", outputs["base"].as_str().unwrap())
        .env("HEAD_SHA", "head")
        .env(
            "SELECT_TREE_GUARD_MODE",
            outputs["tree-guard-mode"].as_str().unwrap(),
        )
        .env("SELECT_PYTEST", outputs["pytest"].as_str().unwrap_or(""))
        .env("NEEDS_JSON", needs.to_string());
    for (output, variable) in TIER_OUTPUTS {
        command.env(variable, outputs[output].as_str().unwrap_or(""));
    }
    command.output().unwrap()
}

/// A new full run trusts only a terminal result from the recorded current attempt.
#[test]
fn full_pr_duplicate_requires_current_terminal_attempt() {
    let workflow = workflow();
    let selector = step_named(&workflow["jobs"]["select"], "Select test suites").unwrap()["run"]
        .as_str()
        .unwrap()
        .replace("${{ github.event_name }}", "pull_request");
    let gate = step_named(&workflow["jobs"]["ci-gate"], "Gate").unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let merge = "a".repeat(40);
    let head = "b".repeat(40);
    let output = fixture.path().join("output");
    let shims = r#"
        gh() {
          case "$2" in
            */statuses\?*) cat statuses ;;
            */actions/workflows/tests.yml/runs\?*) cat runs ;;
            *) return 22 ;;
          esac
        }
        env() {
          while [[ $# -gt 0 && "$1" != -- ]]; do shift; done
          shift
          command env -u GH_TOKEN "$POLICY" "$@"
        }
    "#;
    for (conclusion, attempt, expected) in [
        ("unavailable", 1, true),
        ("cancelled", 1, true),
        ("failure", 1, false),
        ("failure", 2, true),
    ] {
        let runs = json!({"total_count": 1, "workflow_runs": [{"id": 11,
            "head_sha": head, "event": "pull_request", "run_attempt": attempt,
            "status": "completed", "conclusion": conclusion}]});
        let statuses = json!([{"context": "train-ci", "state": "failure",
            "creator": {"login": "github-actions[bot]"},
            "description": format!("{merge} pr 37 run 11 attempt 1")}]);
        if conclusion != "unavailable" {
            std::fs::write(fixture.path().join("runs"), runs.to_string()).unwrap();
        }
        std::fs::write(fixture.path().join("statuses"), statuses.to_string()).unwrap();
        std::fs::write(&output, "").unwrap();
        let result = Command::new("bash")
            .args([
                "-e",
                "-o",
                "pipefail",
                "-c",
                &format!("{shims}\n{selector}"),
            ])
            .current_dir(fixture.path())
            .env_clear()
            .envs([
                ("PATH", "/usr/bin:/bin"),
                ("REUSE_FULL", "false"),
                ("BASE_SHA", "base"),
                ("PR_ACTION", "labeled"),
                ("PR_BASE_REF", "main"),
                ("PR_HEAD_REF", "land/train-fixture"),
                ("PR_LABELS", "[]"),
                ("GITHUB_REPOSITORY", "fixture/repo"),
                ("PR_NUMBER", "37"),
                ("GITHUB_RUN_ID", "12"),
            ])
            .env("POLICY", env!("CARGO_BIN_EXE_plangraph"))
            .env("HEAD_SHA", &head)
            .env("GITHUB_SHA", &merge)
            .env("RUNNER_TEMP", fixture.path())
            .env("GITHUB_OUTPUT", &output)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let outputs: BTreeMap<_, _> = std::fs::read_to_string(&output)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        if expected {
            assert_eq!(outputs.get("full").map(String::as_str), Some("true"));
            assert!(!outputs.contains_key("duplicate"));
        }
        let result = run_gate(
            gate,
            "pull_request",
            "land/train-fixture",
            &json!(outputs),
            "success",
            env!("CARGO_BIN_EXE_plangraph"),
        );
        assert_eq!(
            result.status.success(),
            expected,
            "{conclusion}, attempt {attempt}: {result:?}"
        );
        if !expected {
            assert!(String::from_utf8_lossy(&result.stderr)
                .contains("the completed full run of this pull request and head failed"));
        }
    }
}

/// Replay the build-free probe and the base-pinned verdict against real event commits.
#[test]
fn change_class_selects_docs_and_rejects_unverified_claims() {
    super::docs_only::replay();
}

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
          echo "base=$BASE_SHA" >> "$GITHUB_OUTPUT"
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
        let mode = if expected == "evidence=fixture" {
            "tree-guard-mode=reused\n"
        } else {
            ""
        };
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            format!("{expected}\nbase=base\n{mode}")
        );
        std::fs::remove_file(&output).unwrap();
    }
}

/// The gate passes event and pull request metadata to the base policy and honors its verdict.
#[test]
fn base_policy_controls_the_required_verdict() {
    let workflow = workflow();
    let gate = step_named(&workflow["jobs"]["ci-gate"], "Gate").unwrap()["run"]
        .as_str()
        .unwrap();
    let policy = r#"
        fixture_policy() {
          if [ "$EVENT" = pull_request ] || [ "$EVENT" = merge_group ]; then
            [ "$CI_TREE_GUARD_BASE:$CI_TREE_GUARD_HEAD" = base:head ] || return 22
          else
            [ -z "${CI_TREE_GUARD_BASE:-}${CI_TREE_GUARD_HEAD:-}" ] || return 22
          fi
          [ "$*" = "ci gate --needs fixture --event $EVENT --base-ref main --head-ref land/train-fixture --labels []" ] || return 23
          return "$GATE_STATUS"
        }
    "#;
    let full_tier = TIER_OUTPUTS
        .map(|(output, variable)| (variable, if output == "full" { "true" } else { "" }));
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
                .env("BASE_SHA", "base")
                .env("HEAD_SHA", "head")
                .env("SELECT_TREE_GUARD_MODE", "required")
                .env("SELECT_PYTEST", "true")
                .env("SELECT_BASE", "base")
                .env("GATE_STATUS", status)
                .envs(full_tier)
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
