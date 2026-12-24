//! Replay the workflow fast path for specs and changelog fragments.
use super::{steps, workflow, Command};

/// Replay the changelog command for each spec-only event with Cargo recorded.
fn replay_changelog(event: &str) {
    let workflow = workflow();
    let steps = super::steps(&workflow["jobs"]["changelog-docs"]);
    let guard = steps
        .iter()
        .find(|step| step["env"]["DOCS_ONLY_BASE"].is_string())
        .unwrap();
    let command = guard["run"].as_str().unwrap();
    let dir = tempfile::tempdir().unwrap();
    pg_worker_core::executable_test_support::write_ready_script(
        dir.path(),
        "cargo",
        "#!/bin/sh\nprintf '%s|%s\\n' \"$CHANGELOG_BASE\" \"$*\"\n",
    );
    let cargo = "run --locked --quiet --manifest-path rust/Cargo.toml -p";
    let native = "pg-policy -- --check-changelog-docs";
    // Any other change, a fragment that a test reads and a mixed one alike, keeps a changelog check:
    // the repository guards hold it on a pull request.
    let other = match event {
        "pull_request" => {
            "plangraph-cli --bin plangraph -- ci repository-guards --base event-base --head event-head"
        }
        _ => native,
    };
    for (docs_base, expected) in [
        ("spec-base", format!("spec-base|{cargo} {native}\n")),
        ("", format!("other-base|{cargo} {other}\n")),
    ] {
        let out = Command::new("bash")
            .args(["-ec", command])
            .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
            .env("GITHUB_EVENT_NAME", event)
            .env("DOCS_ONLY_BASE", docs_base)
            .env("CHANGELOG_BASE", "other-base")
            .env("PRECHECK_BASE", "event-base")
            .env("PRECHECK_HEAD", "event-head")
            .output()
            .unwrap();
        assert!(out.status.success(), "{event}: {out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected, "{event}");
    }
    let links = super::step_named(
        &workflow["jobs"]["changelog-docs"],
        "Check spec skill links",
    )
    .unwrap();
    let check = links["run"].as_str().unwrap();
    // The shared rule answers for the step; pg-policy's own test drives it over real ranges.
    assert!(links["env"]["DOCS_ONLY_HEAD"].is_null(), "{links:?}");
    let script = format!(
        "cargo() {{ test \"$*\" = 'run --locked --quiet --manifest-path rust/Cargo.toml -p pg-policy -- --skill-links-can-break base' && echo \"$ANSWER\"; }}\n\
         python3() {{ printf '%s\\n' \"$*\"; }}\n{check}"
    );
    let checked = "tests/test_skill_mcpsetup_split.py McpSetupSplitTests.test_no_dead_skill_paths_in_tracked_files\n";
    for (answer, expected) in [("true", checked), ("false", "")] {
        let out = Command::new("bash")
            .args(["-ec", &script])
            .env("SPEC_BASE", "base")
            .env("ANSWER", answer)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected, "{event}");
    }
}

/// Spec-only pull requests do not restore the broad Rust test cache.
#[test]
fn spec_only_pull_request_uses_only_native_changelog_guard() {
    let workflow = workflow();
    let cache = steps(&workflow["jobs"]["changelog-docs"])
        .into_iter()
        .find(|step| step["uses"] == "actions/cache/restore@v4")
        .unwrap();
    assert!(cache["if"]
        .as_str()
        .unwrap()
        .contains("needs.select.outputs.docs-only-head == ''"));
    replay_changelog("pull_request");
}

/// Spec-only queue candidates retain the same reduced guard set.
#[test]
fn spec_only_merge_group_uses_only_native_changelog_guard() {
    replay_changelog("merge_group");
}

/// A docs-only head publishes its own base and the text-only mode and records no main coverage. Every
/// other change takes the selector's answers.
#[test]
fn the_docs_only_answer_picks_the_published_base_mode_and_coverage_record() {
    let workflow = workflow();
    let outputs = &workflow["jobs"]["select"]["outputs"];
    assert_eq!(
        outputs["base"],
        "${{ steps.docs-only.outputs.base || steps.sel.outputs.base }}"
    );
    assert_eq!(
        outputs["tree-guard-mode"],
        "${{ steps.docs-only.outputs.head != '' && 'text-only' || steps.sel.outputs.tree-guard-mode }}"
    );
    let record = super::step_named(&workflow["jobs"]["ci-gate"], "Record main coverage").unwrap();
    assert!(record["if"]
        .as_str()
        .unwrap()
        .contains("needs.select.outputs.docs-only-head == ''"));
}

/// Build the smaller gate from the real comparison base only after that base carries it.
#[test]
fn spec_only_gate_builds_pg_policy_only_when_base_owns_it() {
    let workflow = workflow();
    let build =
        super::step_named(&workflow["jobs"]["ci-gate"], "Build the base CI policy").unwrap();
    let script = build["run"].as_str().unwrap();
    let shims = r#"
      git() {
        case "$*" in
          "archive $BASE_SHA") printf 'source:%s\n' "$BASE_SHA" ;;
          "cat-file -e $BASE_SHA:rust/plangraph-cli/src/ci_select/mod.rs") return 0 ;;
          "cat-file -e $BASE_SHA:rust/pg-policy/src/ci_docs_only.rs") test "$MODERN" = yes ;;
          *) return 31 ;;
        esac
      }
      tar() { cat; }
      cargo() { printf '%s\n' "$*"; }
    "#;
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("env");
    for (docs_head, modern, package, binary, variable) in [
        (
            "head",
            "yes",
            "pg-policy",
            "pg-policy",
            "CI_BASE_DOCS_POLICY",
        ),
        ("head", "no", "plangraph-cli", "plangraph", "CI_BASE_POLICY"),
        ("", "yes", "plangraph-cli", "plangraph", "CI_BASE_POLICY"),
    ] {
        std::fs::write(&output, "").unwrap();
        let result = Command::new("bash")
            .args(["-ec", &format!("{shims}\n{script}")])
            .env("BASE_SHA", "reviewed-base")
            .env("DOCS_ONLY_HEAD", docs_head)
            .env("MODERN", modern)
            .env("RUNNER_TEMP", dir.path())
            .env("GITHUB_ENV", &output)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert_eq!(stdout, format!("source:reviewed-base\nbuild --quiet --locked --manifest-path rust/Cargo.toml -p {package} --bin {binary}\n"));
        let environment = std::fs::read_to_string(&output).unwrap();
        assert!(
            environment.starts_with(&format!("{variable}="))
                && environment.ends_with(&format!("/{binary}\n")),
            "{environment}"
        );
    }
}

/// A failed selection reaches the pinned verdict without a spurious mode error.
#[test]
fn failed_selector_keeps_its_verdict_diagnostic() {
    let workflow = workflow();
    let gate = super::step_named(&workflow["jobs"]["ci-gate"], "Gate").unwrap();
    assert_eq!(gate["env"]["SELECT_RESULT"], "${{ needs.select.result }}");
    let dir = tempfile::tempdir().unwrap();
    for event in ["pull_request", "merge_group"] {
        let out = Command::new("bash")
            .current_dir(dir.path())
            .args(["-ec", gate["run"].as_str().unwrap()])
            .env("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph"))
            .env("EVENT", event)
            .env("BASE_SHA", "base")
            .env("HEAD_SHA", "head")
            .env("PR_BASE_REF", "main")
            .env("PR_HEAD_REF", "fixture")
            .env("PR_LABELS", "[]")
            .env("SELECT_RESULT", "failure")
            .env("SELECT_TREE_GUARD_MODE", "")
            .env("SELECT_DOCS_ONLY_HEAD", "")
            .env("NEEDS_JSON", r#"{"select":{"result":"failure"}}"#)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains("select: failure"),
            "{out:?}"
        );
        assert!(!stderr.contains("unrecognized tree guard mode"), "{out:?}");
    }
}
