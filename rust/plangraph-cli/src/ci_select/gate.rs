//! Evaluate GitHub's job results for an affected run or a full candidate.
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::selection::{docs_only, KEYS, SUITES};

pub(super) const ALWAYS: [&str; 4] = ["scrub", "file-size", "new-code-lang", "changelog-docs"];
const FOLLOWERS: [(&str, &str); 1] = [("rust-test", "rust")];

const REPOSITORY_GUARDS: &[&[&str]] = &[
    &[
        "test",
        "-p",
        "plangraph-cli",
        "--lib",
        "ci_select::input_tests",
    ],
    &[
        "test",
        "-p",
        "pg-worker-core",
        "--test",
        "executable_fixtures",
    ],
    &["run", "-p", "pg-policy", "--", "--check-changelog-docs"],
    &[
        "test",
        "-p",
        "plangraph-cli",
        "--lib",
        "land::docs_fold::spawner_size_and_prompt_rules_pointer",
    ],
];

/// Run every PR guard in its owning package and report all failures.
pub(super) fn repository_guards() -> Result<(), String> {
    let mut failures = Vec::new();
    for argv in REPOSITORY_GUARDS {
        let (verb, args) = argv.split_first().expect("repository guard Cargo verb");
        let guard = args.last().expect("repository guard name");
        println!("repository guard: {guard}");
        let result = Command::new("cargo")
            .args([*verb, "--locked", "--manifest-path", "rust/Cargo.toml"])
            .args(args)
            .status();
        match result {
            Ok(status) if status.success() => {}
            Ok(status) => failures.push(format!("{guard}: {status}")),
            Err(error) => failures.push(format!("{guard}: {error}")),
        }
    }
    println!(
        "repository guards: {}/{} passed",
        REPOSITORY_GUARDS.len() - failures.len(),
        REPOSITORY_GUARDS.len()
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Require every guard independently of suite selection.
#[test]
fn repository_guard_list_includes_every_required_guard() {
    assert_eq!(
        REPOSITORY_GUARDS
            .iter()
            .map(|args| args.join(" "))
            .collect::<Vec<_>>(),
        [
            "test -p plangraph-cli --lib ci_select::input_tests",
            "test -p pg-worker-core --test executable_fixtures",
            "run -p pg-policy -- --check-changelog-docs",
            "test -p plangraph-cli --lib land::docs_fold::spawner_size_and_prompt_rules_pointer",
        ]
    );
}

static DISPATCH_EVIDENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[1-9][0-9]* attempt [1-9][0-9]* workflow [0-9a-f]{40}\z").unwrap()
});

/// Determine whether a GitHub event requests full coverage.
pub(super) fn full_required(event: &str, base: &str, head: &str, labels: &[Value]) -> bool {
    let train = head.starts_with("land/train-");
    let has_label = |name| labels.iter().any(|value| value == name);
    if event == "workflow_dispatch" {
        return train || head.starts_with("batch/") || head.starts_with("train/");
    }
    event == "pull_request"
        && base == "main"
        && !has_label("land-part")
        && (train || has_label("ci-full"))
}

/// Whether the workflow recorded proof of an earlier, equivalent full dispatch.
pub(super) fn reused(outputs: &Value) -> bool {
    outputs["full"] == "true"
        && outputs["tested"] == "true"
        && outputs["evidence"]
            .as_str()
            .is_some_and(|text| DISPATCH_EVIDENCE.is_match(text))
        && SUITES.into_iter().all(|suite| outputs[suite] == "false")
}

/// Verify the selector's coordinates and require the always-on policy checks on the docs-only path.
pub(super) fn docs_only_verdict(
    root: &Path,
    needs: &Value,
    event: &str,
    base: &str,
    head: &str,
) -> Result<(), String> {
    let outputs = &needs["select"]["outputs"];
    if outputs["base"] != base
        || outputs["docs-only-head"] != head
        || !docs_only(root, event, base, head)
    {
        return Err(format!(
            "docs-only selection is unverified for {head} against {base}"
        ));
    }
    if KEYS
        .into_iter()
        .chain([
            "affected",
            "tested",
            "duplicate",
            "evidence",
            "rust-packages",
            "windows-required",
        ])
        .any(|key| {
            outputs[key]
                .as_str()
                .is_some_and(|value| !value.is_empty() && value != "false")
        })
    {
        return Err("docs-only selection also requested other suites or reuse".into());
    }
    for name in std::iter::once("select").chain(ALWAYS) {
        if needs[name]["result"] != "success" {
            return Err(failure(name, &needs[name]));
        }
    }
    for (name, job) in needs.as_object().ok_or("bad needs json")? {
        if job["result"] != "success" && job["result"] != "skipped" {
            return Err(failure(name, job));
        }
    }
    Ok(())
}

/// Return every required job whose result fails to establish coverage.
pub(super) fn problems(needs: &Value, require_full: bool) -> Vec<String> {
    let select = &needs["select"];
    if select["result"] != "success" {
        return vec![failure("select", select)];
    }
    let outputs = &select["outputs"];
    if require_full {
        match outputs["duplicate"].as_str() {
            Some("success") => return vec![],
            Some("failure") => {
                return vec![
                    "ci-gate: the completed full run of this pull request and head failed".into(),
                ]
            }
            _ => {}
        }
    }
    let mut problems = Vec::new();
    if require_full && outputs["full"] != "true" && outputs["tested"] != "true" {
        problems
            .push("select: merge candidate ran the affected selection, not the full suite".into());
    }
    let local_full = outputs["full"] == "true" && !reused(outputs);
    let required = ALWAYS
        .into_iter()
        .map(|job| (job, true))
        .chain(
            SUITES
                .into_iter()
                .map(|job| (job, local_full || outputs[job] != "false")),
        )
        .chain(FOLLOWERS.into_iter().map(|(job, leader)| {
            (
                job,
                outputs["affected"] != "true" && (local_full || outputs[leader] != "false"),
            )
        }));
    for (job, required) in required {
        if required && needs[job]["result"] != "success" {
            problems.push(failure(job, &needs[job]));
        }
    }
    problems
}

/// Describe a failed or absent result for a required job.
fn failure(name: &str, job: &Value) -> String {
    let result = &job["result"];
    if result.is_null() {
        format!("{name}: missing")
    } else if let Some(result) = result.as_str() {
        format!("{name}: {result}")
    } else {
        format!("{name}: {result}")
    }
}
