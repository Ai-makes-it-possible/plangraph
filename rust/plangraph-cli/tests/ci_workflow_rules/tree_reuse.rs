//! Drive the CI event policy through the workflow's actual selector and gate.
use super::{steps, workflow};
use std::process::Command;

/// Train labels and branch names cannot promote a PR to the merge queue's full tier.
#[test]
fn exact_tree_reuse_or_full_ci() {
    let workflow = workflow();
    let selector = steps(&workflow["jobs"]["select"])
        .into_iter()
        .find(|step| step["id"] == "sel")
        .unwrap()["run"]
        .as_str()
        .unwrap();
    let gate = steps(&workflow["jobs"]["ci-gate"])
        .into_iter()
        .find(|step| step["name"] == "Gate")
        .unwrap()["run"]
        .as_str()
        .unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let output = fixture.path().join("output");
    let script = r#"
        cargo() {
          case "$*" in
            *'ci select --affected --base base --head head --event pull_request')
              printf '%s\n' full=false affected=true pytest=true >> "$GITHUB_OUTPUT" ;;
            *'ci select --full')
              printf '%s\n' full=true pytest=true pytest-postgres=true rust=true rust-worker=true rust-spike=true browser=true >> "$GITHUB_OUTPUT" ;;
            *) return 22 ;;
          esac
        }
        fixture_policy() {
          [ "$*" = "ci gate --needs fixture --event $EVENT" ] || return 23
          echo gate=checked >> "$GITHUB_OUTPUT"
          return "$GATE_STATUS"
        }
    "#;
    for (event, action, full, pytest) in [
        ("pull_request", "opened", false, true),
        ("pull_request", "labeled", false, true),
        ("pull_request", "synchronize", false, true),
        ("merge_group", "checks_requested", true, true),
        ("workflow_dispatch", "", true, true),
        ("push", "", false, false),
    ] {
        let (base, expected_base) = if event == "workflow_dispatch" {
            ("", "origin/main")
        } else {
            ("base", "base")
        };
        std::fs::write(&output, "").unwrap();
        let result = Command::new("bash")
            .args([
                "-euo",
                "pipefail",
                "-c",
                &format!(
                    "{script}\n({selector}\n)\nSELECT_FULL=$(sed -n 's/^full=//p' \"$GITHUB_OUTPUT\")\n{gate}"
                ),
            ])
            .env("EVENT", event)
            .env("BASE_SHA", base)
            .env("HEAD_SHA", "head")
            .env("GITHUB_OUTPUT", &output)
            .env("PR_BASE_REF", "main")
            .env("PR_HEAD_REF", "land/train-fixture")
            .env("PR_LABELS", r#"["ci-full"]"#)
            .env("PR_ACTION", action)
            .env("CI_BASE_POLICY", "fixture_policy")
            .env("NEEDS_JSON", "fixture")
            .env("GATE_STATUS", "0")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{event}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let outputs = std::fs::read_to_string(&output).unwrap();
        for expected in [
            format!("full={full}"),
            format!("pytest={pytest}"),
            format!("base={expected_base}"),
            "gate=checked".into(),
        ] {
            assert!(
                outputs.lines().any(|line| line == expected),
                "{event}: {outputs}"
            );
        }
        if event == "push" {
            for suite in [
                "pytest-postgres",
                "rust",
                "rust-worker",
                "rust-spike",
                "browser",
            ] {
                assert!(outputs.lines().any(|line| line == format!("{suite}=false")));
            }
        }
    }
}

/// The gate refuses a successful job rollup when its tier disagrees with the hosting event.
#[test]
fn only_eligible_checkouts_record_a_tested_tree() {
    let workflow = workflow();
    let gate = steps(&workflow["jobs"]["ci-gate"])
        .into_iter()
        .find(|step| step["name"] == "Gate")
        .unwrap()["run"]
        .as_str()
        .unwrap();
    for (event, full, gate_status, succeeds) in [
        ("pull_request", "true", "0", false),
        ("merge_group", "false", "0", false),
        ("workflow_dispatch", "false", "0", false),
        ("push", "true", "0", false),
        ("merge_group", "true", "1", false),
        ("merge_group", "true", "0", true),
    ] {
        let result = Command::new("bash")
            .args([
                "-euo",
                "pipefail",
                "-c",
                &format!("fixture_policy() {{ return $GATE_STATUS; }}\n{gate}"),
            ])
            .env("EVENT", event)
            .env("SELECT_FULL", full)
            .env("CI_BASE_POLICY", "fixture_policy")
            .env("NEEDS_JSON", "fixture")
            .env("GATE_STATUS", gate_status)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), succeeds, "{event} full={full}");
    }
}
