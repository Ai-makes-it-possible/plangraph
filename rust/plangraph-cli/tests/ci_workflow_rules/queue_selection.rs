use super::{
    gate_command, json, run_gate, selector_replay, step_named, workflow, Path, SUITES, TIER_OUTPUTS,
};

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
    let wf = workflow();
    let step = step_named(&wf["jobs"]["ci-gate"], "Record main coverage").unwrap();
    let tier = step["env"]["COVERAGE"].as_str().unwrap();
    assert_eq!(
        tier,
        "${{ needs.select.outputs.full == 'true' && 'full' || 'selected' }}"
    );
    assert!(step["if"]
        .as_str()
        .unwrap()
        .contains("github.event_name == 'merge_group'"));
    let script = step["run"].as_str().unwrap();
    let root = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let write = |file, value: serde_json::Value| {
        std::fs::write(root.path().join(file), value.to_string()).unwrap()
    };
    write(
        "runs",
        json!({"workflow_runs":[{"id":42,"run_attempt":2,"event":"merge_group",
        "head_sha":head,"repository":{"id":7},"head_repository":{"id":7},
        "status":"completed","conclusion":"success","path":".github/workflows/tests.yml"}]}),
    );
    for (full, coverage) in [(false, "selected"), (true, "full")] {
        let result = std::process::Command::new("bash")
            .args([
                "-ec",
                &format!("gh() {{ printf '%s\\n' \"$@\"; }}\n{script}"),
            ])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("COVERAGE", coverage)
            .env("GITHUB_REPOSITORY", "fixture/repo")
            .env("GITHUB_SHA", &head)
            .env("GITHUB_RUN_ID", "42")
            .env("GITHUB_RUN_ATTEMPT", "2")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let call = String::from_utf8(result.stdout).unwrap();
        let fields = call
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            call.lines().nth(1),
            Some(format!("repos/fixture/repo/statuses/{head}").as_str())
        );
        assert_eq!(
            fields["description"],
            format!("{coverage} run 42 attempt 2")
        );
        write(
            "statuses",
            json!([{"context":fields["context"],"state":fields["state"],
            "creator":{"id":41898282},"description":fields["description"]}]),
        );
        let args = "ci select --event schedule --head-ref main --statuses statuses --runs runs --repo-id 7 --head";
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root.path())
            .env_remove("GITHUB_OUTPUT")
            .env_remove("PLANGRAPH_CI_APP_ID")
            .args(args.split_ascii_whitespace())
            .arg(&head)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .contains("schedule-idle=true"),
            full
        );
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

/// A base that knows `select-by-base` but not range selection judges only a full merge group, so the
/// selector keeps `--full` for it.
#[test]
fn merge_group_keeps_full_selection_for_a_base_without_range_selection() {
    use super::super::bindings::{git, write};
    let wf = workflow();
    let step = super::super::steps(&wf["jobs"]["select"])
        .into_iter()
        .find(|step| step["id"] == "sel")
        .unwrap();
    let script = step["run"].as_str().unwrap();
    let tail = &script[script.find("args=(--event").unwrap()..];
    let by_base = "rust/plangraph-cli/src/ci_select/by_base.rs";
    let selection = "rust/plangraph-cli/src/ci_select/selection.rs";
    let fragment = "capabilities.d/CI-MERGE-GROUP-WITHIN-25-MIN-1.toml";
    for (files, legacy, routed) in [
        (&[(by_base, "")][..], true, true),
        (&[(selection, "// no marker\n")], true, false),
        (
            &[
                (by_base, ""),
                (selection, "// Queue coverage policy version 1.\n"),
            ],
            false,
            true,
        ),
        (&[(by_base, ""), (fragment, "# rollout\n")], false, true),
    ] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        git(root, &["init", "-q"]);
        for (path, contents) in files {
            write(&root.join(path), contents);
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let base = git(root, &["rev-parse", "HEAD"]);
        for event in ["merge_group", "pull_request"] {
            let command = tail.replace("${{ github.event_name }}", event);
            let output = std::process::Command::new("bash")
                .args([
                    "-euo",
                    "pipefail",
                    "-c",
                    &format!("env() {{ printf '%s\\n' \"$@\"; }}\nextra=()\n{command}"),
                ])
                .current_dir(root)
                .env("BASE_SHA", &base)
                .env("HEAD_SHA", &base)
                .env("PR_BASE_REF", "main")
                .env("PR_HEAD_REF", "queue/demo")
                .env("PR_LABELS", "[]")
                .env("CI_BASE_POLICY", "base-policy")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let args = String::from_utf8(output.stdout).unwrap();
            let has = |word: &str| args.lines().any(|line| line == word);
            assert_eq!(
                has("--full"),
                legacy && event == "merge_group",
                "{files:?} {event}: {args}"
            );
            assert_eq!(has("select-by-base"), routed, "{args}");
        }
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
