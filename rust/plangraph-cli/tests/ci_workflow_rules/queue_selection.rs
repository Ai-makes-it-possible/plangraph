use super::{json, run_gate, selector_replay, step_named, workflow, Path, SUITES, TIER_OUTPUTS};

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
        "ci-gate",
    ] {
        assert!(
            jobs[job]["if"]
                .as_str()
                .unwrap()
                .contains("needs.select.outputs.schedule-idle != 'true'"),
            "{job}"
        );
    }
    let spike_pool = step_named(
        &jobs["select"],
        "Resolve the merge-queue Rust replay runner",
    )
    .unwrap();
    assert_eq!(
        spike_pool["if"],
        "github.event_name == 'merge_group' && steps.docs-only.outputs.head == ''"
    );
    assert!(jobs["rust-spike"]["runs-on"].as_str().unwrap().starts_with(
        "${{ github.event_name == 'merge_group' && (needs.select.outputs.queue-linux-runner"
    ));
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
    }
    for path in ["src/plangraph/render.py", "src/tool.py"] {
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
            assert_eq!(queue[suite], pr[suite], "{path} {suite}");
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

/// Missing queue coordinates cannot fall back to an executable from the candidate.
#[test]
fn queue_gate_refuses_a_missing_base_without_running_candidate_policy() {
    let wf = workflow();
    let gate = step_named(&wf["jobs"]["ci-gate"], "Gate").unwrap();
    let script = gate["run"].as_str().unwrap();
    for base in ["", &"0".repeat(40)] {
        let output = std::process::Command::new("bash")
            .args([
                "-ec",
                &format!("cargo() {{ echo candidate-policy-ran; }}\n{script}"),
            ])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("EVENT", "merge_group")
            .env("BASE_SHA", base)
            .env("PR_BASE_REF", "main")
            .env("PR_HEAD_REF", "queue/demo")
            .env("PR_LABELS", "[]")
            .env("NEEDS_JSON", "{}")
            .env("SELECT_FULL", "true")
            .env("SELECT_AFFECTED", "")
            .env("SELECT_TESTED", "")
            .env("SELECT_DUPLICATE", "")
            .env("SELECT_RUST_PACKAGES", "")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains("merge-group comparison base is unavailable"));
    }
}
