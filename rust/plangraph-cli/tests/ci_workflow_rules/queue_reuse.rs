//! A push to main of a commit that passed as a merge group starts no suites.
use super::bindings::{job_outputs, needs_outputs, step_env, step_outputs};
use super::tree_reuse::selector_replay::{self, SUITES};
use super::{jobs, json, step_named, workflow, Command, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// Jobs that are no test suite: the selection, the publisher, the policy guards, the README smoke and the gate.
const NOT_SUITES: [&str; 8] = [
    "select",
    "base-policy",
    "scrub",
    "file-size",
    "new-code-lang",
    "changelog-docs",
    "readme-clean",
    "ci-gate",
];
const PROOF: &str = "merge-group run 42 attempt 2";

/// The passed merge-group run of the pushed commit; `@HEAD@` stands for that commit.
fn passed() -> Value {
    json!({"id": 42, "run_attempt": 2, "event": "merge_group", "head_sha": "@HEAD@",
        "status": "completed", "conclusion": "success", "path": ".github/workflows/tests.yml",
        "repository": {"id": 77}, "head_repository": {"id": 77}})
}

/// Replay the selection step for a source push; `None` makes the listing fail as an API error does.
fn select(event: &str, head_ref: &str, runs: Option<&[Value]>) -> BTreeMap<String, String> {
    let source =
        std::fs::read_to_string(super::root().join(".github/workflows/tests.yml")).unwrap();
    let listing = runs.map(|runs| json!({"workflow_runs": runs}).to_string());
    let mut outputs = selector_replay::replay_with(
        &selector_replay::selector(&source),
        Path::new(env!("CARGO_BIN_EXE_plangraph")),
        event,
        head_ref,
        "src/tool.py",
        listing.as_deref(),
    );
    outputs.remove("base");
    let written = outputs.iter().map(|(n, v)| (n.as_str(), v.as_str()));
    job_outputs("select", &step_outputs("sel", written))
}

/// Whether a top-level conjunct of the condition requires a flag the selection set to false.
/// A parenthesized group decides nothing here, and an alternative beside the conjuncts refuses.
fn skipped(condition: &str, outputs: &BTreeMap<String, String>) -> bool {
    // Parentheses and operators inside a string literal are text, not structure.
    let mut quoted = false;
    let masked = condition.chars().map(|c| {
        quoted ^= c == '\'';
        if quoted && "()&|".contains(c) {
            '_'
        } else {
            c
        }
    });
    let mut depth = 0;
    let top: String = masked
        .filter(|&c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth == 0 && c != ')'
        })
        .collect();
    !top.contains("||")
        && top.split("&&").any(|part| {
            part.trim()
                .strip_prefix("needs.select.outputs.")
                .and_then(|part| part.strip_suffix(" == 'true'"))
                .and_then(|flag| outputs.get(flag))
                .is_some_and(|value| value == "false")
        })
}

/// Replay ci-gate's verdict and summary line over a push whose suites were all skipped.
fn gate(outputs: &BTreeMap<String, String>) -> String {
    let workflow = workflow();
    let step = step_named(&workflow["jobs"]["ci-gate"], "Gate").unwrap();
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for id in workflow["jobs"]["ci-gate"]["needs"].as_array().unwrap() {
        let id = id.as_str().unwrap();
        if id != "select" {
            let result = if NOT_SUITES.contains(&id) {
                "success"
            } else {
                "skipped"
            };
            needs[id] = json!({"result": result});
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let summary = dir.path().join("summary");
    let result = Command::new("bash")
        .args(["-c", step["run"].as_str().unwrap()])
        .current_dir(dir.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph"))
        .env("NEEDS_JSON", needs.to_string())
        .env("EVENT", "push")
        .env("BASE_SHA", "a".repeat(40))
        .env("HEAD_SHA", "")
        .env("PR_BASE_REF", "")
        .env("PR_HEAD_REF", "main")
        .env("PR_LABELS", "[]")
        .env("SELECT_RESULT", "success")
        .env("SELECT_TREE_GUARD_MODE", &outputs["tree-guard-mode"])
        .env("SELECT_DOCS_ONLY_HEAD", "")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    // The line is the workflow's own, so it needs nothing from the base commit's binary.
    let name = "Name the merge-group run this push relies on";
    let step = step_named(&workflow["jobs"]["ci-gate"], name).unwrap();
    assert_eq!(
        step["if"],
        "${{ github.event_name == 'push' && startsWith(needs.select.outputs.evidence, 'merge-group run ') }}"
    );
    let result = Command::new("bash")
        .args(["-c", step["run"].as_str().unwrap()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GITHUB_STEP_SUMMARY", &summary)
        .envs(step_env("ci-gate", name, &needs_outputs("select", outputs)))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    std::fs::read_to_string(summary).unwrap()
}

/// The proven push skips every suite job, and the green gate names the run it relies on.
#[test]
fn a_push_of_a_passed_merge_group_commit_skips_every_suite_and_the_gate_names_the_run() {
    let outputs = select("push", "main", Some(&[passed()]));
    for flag in SUITES.into_iter().chain(["full"]) {
        assert_eq!(outputs[flag], "false", "{outputs:?}");
    }
    assert_eq!(outputs["tested"], "true");
    assert_eq!(outputs["evidence"], PROOF);
    let workflow = workflow();
    for (id, job) in jobs(&workflow) {
        if !NOT_SUITES.contains(&id.as_str()) {
            let condition = job["if"].as_str().unwrap();
            assert!(skipped(condition, &outputs), "{id} still runs: {condition}");
        }
    }
    // A parenthesis inside a string opens no group that could hide an alternative.
    let hidden = "needs.select.outputs.rust == 'true' && contains(github.ref, '(x') || true";
    assert!(!skipped(hidden, &outputs));
    let literal = "needs.select.outputs.rust == 'true' && github.ref != '(a || b)'";
    assert!(skipped(literal, &outputs));
    let summary = gate(&outputs);
    assert!(summary.contains(PROOF), "{summary}");
}

/// No passed run of this commit, repository and workflow, or no answer, selects as before.
#[test]
fn a_push_without_a_passed_merge_group_run_selects_as_before() {
    let ordinary = select("push", "main", Some(&[]));
    assert_eq!(ordinary["pytest"], "true", "{ordinary:?}");
    assert!(!ordinary.contains_key("tested"), "{ordinary:?}");
    let changed = |field: &str, value: Value| {
        let mut run = passed();
        *run.pointer_mut(field).unwrap() = value;
        run
    };
    let mut newer_failure = changed("/conclusion", json!("failure"));
    newer_failure["id"] = json!(43);
    for (case, runs) in [
        ("unfinished", vec![changed("/status", json!("in_progress"))]),
        ("failed", vec![changed("/conclusion", json!("failure"))]),
        (
            "cancelled",
            vec![changed("/conclusion", json!("cancelled"))],
        ),
        ("newer failure", vec![passed(), newer_failure]),
        (
            "other event",
            vec![changed("/event", json!("pull_request"))],
        ),
        (
            "other commit",
            vec![changed("/head_sha", json!("b".repeat(40)))],
        ),
        (
            "other repository",
            vec![changed("/repository/id", json!(78))],
        ),
        ("fork head", vec![changed("/head_repository/id", json!(78))]),
        (
            "other workflow",
            vec![changed("/path", json!(".github/workflows/other.yml"))],
        ),
    ] {
        assert_eq!(select("push", "main", Some(&runs)), ordinary, "{case}");
    }
    assert_eq!(select("push", "main", None), ordinary, "API error");
    assert_eq!(
        select("push", "feature", Some(&[passed()]))["pytest"],
        "true",
        "a push of another branch"
    );
}

/// The publisher reads no selection output, so a push that skips the suites still publishes.
#[test]
fn the_publisher_runs_on_main_whatever_the_selection_says() {
    let workflow = workflow();
    let publisher = &workflow["jobs"]["base-policy"];
    assert_eq!(publisher["needs"], "select");
    assert!(!publisher.to_string().contains("needs.select.outputs"));
}
