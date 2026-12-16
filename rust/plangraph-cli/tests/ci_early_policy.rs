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
    assert_eq!(
        condition,
        "${{ github.event_name == 'pull_request' || github.event_name == 'push' }}"
    );
    let gate = &jobs["ci-gate"];
    assert!(gate["needs"]
        .as_sequence()
        .unwrap()
        .iter()
        .any(|need| need.as_str() == Some("early-policy")));
    let verdict = step(gate, "Gate (early policy)");
    assert_eq!(
        verdict["if"].as_str(),
        Some("${{ always() && needs.select.result != 'skipped' }}")
    );
    assert_eq!(
        verdict["env"]["EARLY"].as_str(),
        Some("${{ needs.early-policy.result }}")
    );
    let script = verdict["run"].as_str().unwrap();
    for (value, success) in [("success", true), ("failure", false), ("", false)] {
        let status = std::process::Command::new("sh")
            .args(["-c", script])
            .env("EARLY", value)
            .status()
            .unwrap();
        assert_eq!(status.success(), success, "{value}");
    }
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

/// Each event checks out the pre-change policy, and public CI uses only public rules.
#[test]
fn scrub_uses_base_policy_without_private_word_list() {
    let source = include_str!("../../../.github/workflows/tests.yml");
    let docs = Yaml::load_from_str(source).unwrap();
    let scrub = &docs[0]["jobs"]["scrub"];
    let policy = scrub["steps"]
        .as_sequence()
        .unwrap()
        .iter()
        .find_map(|step| {
            step.as_mapping_get("with").filter(|with| {
                with.as_mapping_get("path").and_then(Yaml::as_str) == Some("scrub-policy")
            })
        })
        .unwrap();
    assert_eq!(
        policy["ref"].as_str(),
        Some("${{ steps.scrub-base.outputs.ref }}")
    );
    let resolve = step(scrub, "Resolve scrub policy revision");
    assert_eq!(resolve["env"]["BASE"].as_str(), Some("${{ github.event.pull_request.base.sha || github.event.merge_group.base_sha || github.event.before }}"));
    let source_base = "a".repeat(40);
    let candidate = "b".repeat(40);
    let parent = "c".repeat(40);
    let script = format!(
        r#"
git() {{
  case "$*" in
    *refs/remotes/origin/main*) printf '%s\n' "$DEFAULT_TIP" ;;
    *'HEAD^1'*) printf '%s\n' "$PARENT" ;;
    *) return 9 ;;
  esac
}}
GITHUB_OUTPUT=/dev/stdout
{}"#,
        resolve["run"].as_str().unwrap()
    );
    for (base, default_tip, expected) in [
        (
            source_base.as_str(),
            candidate.as_str(),
            source_base.as_str(),
        ),
        ("", source_base.as_str(), source_base.as_str()),
        ("", candidate.as_str(), parent.as_str()),
    ] {
        let report = std::process::Command::new("bash")
            .args(["-c", &script])
            .env("BASE", base)
            .env("DEFAULT_TIP", default_tip)
            .env("PARENT", &parent)
            .env("GITHUB_SHA", &candidate)
            .env("GITHUB_REF", "refs/heads/fixture-dispatch")
            .env("DEFAULT_BRANCH", "main")
            .output()
            .unwrap();
        assert!(report.status.success(), "{report:?}");
        assert_eq!(
            String::from_utf8_lossy(&report.stdout),
            format!("ref={expected}\n")
        );
    }
    assert!(!source.contains("secrets.PLANGRAPH_SCRUB_WORD_LIST"));
    let public = step(scrub, "Scrub public patterns");
    assert!(public["run"]
        .as_str()
        .unwrap()
        .contains("scrub-policy/tools/split/scrub_ci.toml"));
}

/// Hosted CI publishes its merge-queue verdict through the required check context.
#[test]
fn ci_gate_does_not_retain_retired_pr_full_status_publishers() {
    let docs = Yaml::load_from_str(include_str!("../../../.github/workflows/tests.yml")).unwrap();
    let gate = &docs[0]["jobs"]["ci-gate"];
    assert!(gate["permissions"].as_mapping_get("statuses").is_none());
    assert!(gate["steps"].as_sequence().unwrap().iter().all(|step| {
        !step
            .as_mapping_get("run")
            .and_then(Yaml::as_str)
            .is_some_and(|script| script.contains("/statuses/"))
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
}

/// Find the single migration invocation in the early policy job.
fn migration_step<'a, 'input>(early: &'a Yaml<'input>) -> &'a Yaml<'input> {
    let mut steps = early["steps"].as_sequence().unwrap().iter().filter(|step| {
        step.as_mapping_get("run")
            .and_then(Yaml::as_str)
            .is_some_and(|run| run.contains("land-train require-migration"))
    });
    let migration = steps.next().expect("early-policy runs require-migration");
    assert!(steps.next().is_none(), "only one migration invocation");
    migration
}

/// Pass PR inputs as data and check the change from its merge base to its head.
#[test]
fn test_the_step_runs_the_command_on_the_merge_base_and_the_pull_request_body() {
    let docs = Yaml::load_from_str(include_str!("../../../.github/workflows/tests.yml")).unwrap();
    let migration = migration_step(&docs[0]["jobs"]["early-policy"]);
    let env = &migration["env"];
    for (name, field) in [
        ("PR_BODY", "body"),
        ("PR_BASE", "base.sha"),
        ("PR_HEAD", "head.sha"),
    ] {
        assert_eq!(
            env[name].as_str().unwrap(),
            format!("${{{{ github.event.pull_request.{field} }}}}")
        );
    }
    let run = migration["run"].as_str().unwrap();
    assert_eq!(
        run.trim_end(),
        concat!(
            "set -euo pipefail\n",
            "printf '%s\\n' \"$PR_BODY\" > \"$RUNNER_TEMP/pr-body.md\"\n",
            "cargo run --locked --quiet --manifest-path rust/Cargo.toml -p plangraph-cli ",
            "--bin plangraph -- land-train require-migration --repo . ",
            "--base \"$(git merge-base \"$PR_BASE\" \"$PR_HEAD\")\" ",
            "--head \"$PR_HEAD\" --body-file \"$RUNNER_TEMP/pr-body.md\""
        ),
    );
}

/// The migration check blocks early policy on main-bound pull requests.
#[test]
fn test_the_step_is_blocking_and_runs_where_go_verify_runs() {
    let docs = Yaml::load_from_str(include_str!("../../../.github/workflows/tests.yml")).unwrap();
    let jobs = &docs[0]["jobs"];
    let early = &jobs["early-policy"];
    let migration = migration_step(early);
    let full_pr = "github.event_name == 'pull_request' && needs.select.outputs.full == 'true'";
    assert_eq!(
        migration["if"].as_str().unwrap(),
        "${{ github.event_name == 'pull_request' && github.event.pull_request.base.ref == 'main' }}"
    );
    let go_verify = step(&jobs["ci-gate"], "Verify computed GO");
    assert_eq!(
        go_verify["if"].as_str().unwrap(),
        format!("${{{{ success() && {full_pr} }}}}")
    );
    for node in [early, migration] {
        assert!(node.as_mapping_get("continue-on-error").is_none());
    }
}
