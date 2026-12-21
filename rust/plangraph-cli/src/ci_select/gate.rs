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
    repository_guards_with(Path::new("cargo"))
}

/// Run the guard inventory using the supplied Cargo executable.
fn repository_guards_with(cargo: &Path) -> Result<(), String> {
    let mut failures = Vec::new();
    for argv in REPOSITORY_GUARDS {
        let (verb, args) = argv.split_first().expect("repository guard Cargo verb");
        let guard = args.last().expect("repository guard name");
        println!("repository guard: {guard}");
        let mut command = Command::new(cargo);
        command
            .args([*verb, "--locked", "--manifest-path", "rust/Cargo.toml"])
            .args(args);
        if let Err(error) = run_guard(&mut command, verb == &"test") {
            failures.push(format!("{guard}: {error}"));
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

/// Require a passing libtest count in addition to a successful Cargo test exit.
fn run_guard(command: &mut Command, test: bool) -> Result<(), String> {
    let status = if test {
        let output = command
            .args(["--", "--color", "never"])
            .output()
            .map_err(|error| error.to_string())?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        print!("{stdout}");
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        if output.status.success()
            && !stdout.lines().any(|line| {
                line.strip_prefix("test result: ok. ")
                    .and_then(|summary| summary.split_once(" passed;"))
                    .and_then(|(passed, _)| passed.parse::<usize>().ok())
                    .is_some_and(|passed| passed > 0)
            })
        {
            return Err("no passing tests reported".into());
        }
        output.status
    } else {
        command.status().map_err(|error| error.to_string())?
    };
    status
        .success()
        .then_some(())
        .ok_or_else(|| status.to_string())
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

/// Treat a successful zero-match Cargo run as a guard failure and report all failures.
#[cfg(unix)]
#[test]
fn repository_guards_reject_zero_matches_and_report_later_failures() {
    let dir = tempfile::tempdir().unwrap();
    let cargo = pg_worker_core::executable_test_support::write_ready_script(
        dir.path(),
        "cargo",
        r#"#!/bin/sh
case "$*" in
  *--check-changelog-docs) exit 7 ;;
  *executable_fixtures*) printf 'test result: ok. 1 passed; 0 failed\n' ;;
  *) printf 'test result: ok. 0 passed; 0 failed\n' ;;
esac
"#,
    );
    assert_eq!(
        repository_guards_with(&cargo).unwrap_err(),
        concat!(
            "ci_select::input_tests: no passing tests reported\n",
            "--check-changelog-docs: exit status: 7\n",
            "land::docs_fold::spawner_size_and_prompt_rules_pointer: no passing tests reported"
        ),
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
