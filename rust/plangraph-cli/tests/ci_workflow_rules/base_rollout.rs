//! How the queue treats its comparison base: one without range selection, and none at all.
use crate::{
    bindings::{git, write},
    step_named, workflow,
};

/// A base that knows `select-by-base` but not range selection judges only a full merge group, so the
/// selector keeps `--full` for it.
#[test]
fn merge_group_keeps_full_selection_for_a_base_without_range_selection() {
    let wf = workflow();
    let step = crate::steps(&wf["jobs"]["select"])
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
        // The step reads its outputs back after the selector wrote them.
        let outputs = root.join("outputs");
        write(&outputs, "");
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
                .env("GITHUB_OUTPUT", &outputs)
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
