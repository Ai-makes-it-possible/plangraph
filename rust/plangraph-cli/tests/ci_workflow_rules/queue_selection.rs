use super::{
    gate_command, json, run_gate, selector_replay, step_named, workflow, Path, SUITES, TIER_OUTPUTS,
};
#[path = "base_rollout.rs"]
mod base_rollout;
#[path = "main_coverage_receipt.rs"]
mod main_coverage_receipt;

/// The scheduled baseline runs against the default branch every six hours.
#[test]
fn scheduled_full_baseline_has_its_own_concurrency_group() {
    let wf = workflow();
    assert_eq!(wf["on"]["schedule"], json!([{"cron": "0 */6 * * *"}]));
    let group = wf["concurrency"]["group"].as_str().unwrap();
    assert!(group.contains("github.event_name == 'schedule'"));
    assert!(group.contains("github.run_id"));
    let jobs = super::super::jobs(&wf);
    for job in [
        "scrub",
        "file-size",
        "new-code-lang",
        "changelog-docs",
        "readme-clean",
    ] {
        assert!(
            jobs[job]["if"]
                .as_str()
                .unwrap()
                .contains("needs.select.outputs.schedule-idle != 'true'"),
            "{job}"
        );
    }
    // The required check reports on every run; the Rust gate judges an idle scheduled run itself.
    assert_eq!(jobs["ci-gate"]["if"], "${{ always() }}");
    let record = step_named(&jobs["ci-gate"], "Record main coverage").unwrap();
    assert!(record["if"]
        .as_str()
        .unwrap()
        .contains("needs.select.outputs.schedule-idle != 'true'"));
    let spike_pool = step_named(&jobs["select"], "Resolve the merge-queue runner jobs").unwrap();
    assert_eq!(
        spike_pool["if"],
        "github.event_name == 'merge_group' && steps.docs-only.outputs.head == ''"
    );
    let spike = super::super::runner_routing::queue_jobs::expected("rust-spike").unwrap();
    assert_eq!(jobs["rust-spike"]["runs-on"], json!(spike.0));
    for job in ["pytest", "pytest-postgres"] {
        let upload = super::super::steps(&jobs[job])
            .into_iter()
            .find(|step| {
                step["with"]["name"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("pytest-durations-"))
            })
            .unwrap();
        assert_eq!(
            upload["if"],
            "success() && needs.select.outputs.full == 'true'"
        );
    }
    let source =
        std::fs::read_to_string(super::super::root().join(".github/workflows/tests.yml")).unwrap();
    let scheduled = selector_replay::replay(
        &selector_replay::selector(&source),
        Path::new(env!("CARGO_BIN_EXE_plangraph")),
        "schedule",
        "main",
    );
    selector_replay::assert_fresh_full(&scheduled);
    assert_eq!(scheduled["windows-required"], "true");
    let gate = step_named(&jobs["ci-gate"], "Gate").unwrap();
    let cli = env!("CARGO_BIN_EXE_plangraph");
    let mut fresh = json!(scheduled);
    let green = run_gate(gate, "schedule", "main", &fresh, "success", cli);
    assert!(green.status.success(), "{green:?}");
    let skipped = run_gate(gate, "schedule", "main", &fresh, "skipped", cli);
    assert!(
        String::from_utf8_lossy(&skipped.stderr).contains("rust-test: skipped"),
        "{skipped:?}"
    );
    fresh["rust-packages"] = json!("owner");
    let narrowed = run_gate(gate, "schedule", "main", &fresh, "success", cli);
    assert!(!narrowed.status.success(), "{narrowed:?}");
}

/// Replay the workflow with the real CLI and a token-free Cargo shim.
#[test]
fn queue_uses_pr_suite_rules_and_policy_changes_still_run_full() {
    let source =
        std::fs::read_to_string(super::super::root().join(".github/workflows/tests.yml")).unwrap();
    let selector = selector_replay::selector(&source);
    let cli = Path::new(env!("CARGO_BIN_EXE_plangraph"));
    for (event, head_ref, full) in [
        ("merge_group", "queue/fixture", "false"),
        ("pull_request", "feature/fixture", "false"),
        ("pull_request", "land/train-fixture", "true"),
        ("workflow_dispatch", "batch/fixture", "true"),
        ("workflow_dispatch", "main", "false"),
        ("push", "main", "false"),
    ] {
        let outputs = selector_replay::replay(&selector, cli, event, head_ref);
        assert_eq!(outputs["full"], full, "{event} {head_ref}: {outputs:?}");
        assert_ne!(
            outputs.get("windows-required").map(String::as_str),
            Some("true")
        );
    }
    // The queue runs the database suite for every code path; a pull request only for its listed inputs.
    for (path, pr_postgres) in [
        ("src/plangraph/render.py", "true"),
        ("src/tool.py", "false"),
    ] {
        let queue =
            selector_replay::replay_with(&selector, cli, "merge_group", "queue/fixture", path, &[])
                .0;
        let pr = selector_replay::replay_with(
            &selector,
            cli,
            "pull_request",
            "feature/fixture",
            path,
            &[],
        )
        .0;
        for suite in SUITES {
            if suite == "pytest-postgres" {
                assert_eq!(queue[suite], "true", "{path} {suite}");
                assert_eq!(pr[suite], pr_postgres, "{path} {suite}");
            } else {
                assert_eq!(queue[suite], pr[suite], "{path} {suite}");
            }
        }
        assert_eq!(queue["full"], "false", "{path}");
    }
    for path in [
        ".github/workflows/tests.yml",
        ".github/actions/setup-rust/action.yml",
        "rust/plangraph-cli/src/ci_select/gate.rs",
        "rust-toolchain.toml",
        "rust/Cargo.lock",
        "rust/Cargo.toml",
        "rust/test_support/shared.rs",
        "unknown.input",
    ] {
        let (outputs, _) =
            selector_replay::replay_with(&selector, cli, "merge_group", "queue/fixture", path, &[]);
        selector_replay::assert_fresh_full(&outputs);
    }
}

/// A rollout marker in the base lets the Gate step accept a validated narrowed candidate.
#[test]
fn queue_gate_accepts_narrowed_coverage_only_on_a_rollout_base() {
    use super::super::bindings::{git, write};
    let wf = workflow();
    let gate = step_named(&wf["jobs"]["ci-gate"], "Gate").unwrap();
    let cli = env!("CARGO_BIN_EXE_plangraph");
    for (marker, accepted) in [
        (None, false),
        (
            Some((
                "capabilities.d/CI-MERGE-GROUP-WITHIN-25-MIN-1.toml",
                "# rollout\n",
            )),
            true,
        ),
        (
            Some((
                "rust/plangraph-cli/src/ci_select/selection.rs",
                "// Queue coverage policy version 1.\n",
            )),
            true,
        ),
    ] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        git(root, &["init", "-q"]);
        if let Some((path, contents)) = marker {
            write(&root.join(path), contents);
        }
        git(root, &["add", "."]);
        git(root, &["commit", "--allow-empty", "-qm", "base"]);
        let base = git(root, &["rev-parse", "HEAD"]);
        let head = super::super::bindings::commit(root, &[("guide.md", "documentation\n")]);
        let mut select = std::process::Command::new(cli);
        let output = select
            .current_dir(root)
            .args([
                "ci",
                "select",
                "--event",
                "merge_group",
                "--base",
                &base,
                "--head",
                &head,
            ])
            .env_remove("GITHUB_OUTPUT")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let selected = String::from_utf8(output.stdout).unwrap();
        let outputs = selected
            .lines()
            .map(|line| line.split_once('=').unwrap())
            .map(|(key, value)| (key.into(), json!(value)))
            .collect::<serde_json::Map<_, _>>();
        assert_eq!(outputs["full"], "false");
        let result = gate_command(
            gate,
            "merge_group",
            "queue/demo",
            &json!(outputs),
            "skipped",
            cli,
        )
        .current_dir(root)
        .env("HEAD_SHA", head)
        .output()
        .unwrap();
        assert_eq!(result.status.success(), accepted, "{marker:?}: {result:?}");
        if !accepted {
            assert!(
                String::from_utf8_lossy(&result.stderr).contains("Wrong CI tier"),
                "{result:?}"
            );
        }
    }
}

/// Exercise the exact coverage status written by the workflow against the scheduled selector.
#[test]
fn main_coverage_receipt_round_trips_from_the_workflow() {
    main_coverage_receipt::round_trip();
}

/// A legacy base must still get full coverage for the rollout and cannot accept reuse.
#[test]
fn queue_gate_with_a_legacy_base_requires_fresh_full_coverage() {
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
    let affected_pr = run_gate(
        gate,
        "pull_request",
        "feature/fixture",
        &affected,
        "skipped",
        env!("CARGO_BIN_EXE_plangraph"),
    );
    assert!(affected_pr.status.success(), "{affected_pr:?}");
    let mut cases = vec![
        (affected, false),
        (missing_tier, false),
        (full.clone(), true),
    ];
    for (output, value) in [
        ("affected", "true"),
        ("tested", "true"),
        ("duplicate", "success"),
        ("rust-packages", "pg-spawnd"),
    ] {
        let mut inconsistent = full.clone();
        inconsistent[output] = json!(value);
        cases.push((inconsistent, false));
    }
    for (outputs, succeeds) in cases {
        let result = run_gate(
            gate,
            "merge_group",
            "feature/fixture",
            &outputs,
            "success",
            "true",
        );
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), succeeds, "{outputs}: {stderr}");
        if !succeeds {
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
