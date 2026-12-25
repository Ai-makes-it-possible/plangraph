//! Evaluate GitHub's job results for an affected run or a full candidate.
use std::sync::LazyLock;
use std::{env, path::Path};

use regex::Regex;
use serde_json::Value;

use super::{args::Args, guards, selection};

pub(super) use pg_worker_core::ci_docs_only::ALWAYS;
use pg_worker_core::ci_docs_only::{failure, verdict as docs_only_verdict};
use selection::SUITES;
/// Jobs that run beside a selected suite: the job, its suite, and whether an affected run starts it too.
const FOLLOWERS: [(&str, &str, bool); 2] = [
    ("rust-test", "rust", false),
    ("postgres-fixtures", "pytest-postgres", true),
];
/// The keeper report parity job, selected by more than one suite.
const PARITY_JOB: &str = "rust-postgres";
/// The one suite a full merge group may leave out, when it does not reach the interface.
const PATH_BOUND: &str = "ui";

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
    if event == "schedule" {
        return true;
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

/// Whether the selection reaches the keeper report parity job: the database suite or the Rust suite.
/// An output that is missing counts as selected.
pub(super) fn parity_selected(outputs: &Value) -> bool {
    ["pytest-postgres", "rust"]
        .into_iter()
        .any(|suite| outputs[suite] != "false")
}

/// Return every required job whose result fails to establish coverage.
pub(super) fn problems(needs: &Value, require_full: bool, event: &str) -> Vec<String> {
    let select = &needs["select"];
    if select["result"] != "success" {
        return vec![failure("select", select)];
    }
    let outputs = &select["outputs"];
    let required_guards = outputs["tree-guard-mode"] == "required";
    if require_full {
        match outputs["duplicate"].as_str() {
            Some("success") if !required_guards => return vec![],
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
        .chain(SUITES.into_iter().map(|job| {
            (
                job,
                (local_full && !(job == PATH_BOUND && event == "merge_group"))
                    || outputs[job] != "false"
                    || (required_guards && job == "pytest"),
            )
        }))
        .chain(FOLLOWERS.into_iter().map(|(job, leader, in_affected)| {
            (
                job,
                (in_affected || outputs["affected"] != "true")
                    && (local_full || outputs[leader] != "false"),
            )
        }))
        .chain([(PARITY_JOB, local_full || parity_selected(outputs))]);
    for (job, required) in required {
        if required && needs[job]["result"] != "success" {
            problems.push(failure(job, &needs[job]));
        }
    }
    problems
}

/// Judge the workflow's needs object and record dispatch reuse in the environment.
pub(super) fn run(root: &Path, argv: &[String]) -> Result<(), String> {
    let args = Args::parse(
        argv,
        &[],
        &[
            "needs", "event", "base-ref", "head-ref", "labels", "base", "head",
        ],
    )?;
    let needs: Value =
        serde_json::from_str(args.required("needs")?).map_err(|_| "bad needs json")?;
    if needs["select"]["outputs"]["docs-only-head"]
        .as_str()
        .is_some_and(|head| !head.is_empty())
    {
        docs_only_verdict(
            root,
            &needs,
            args.get("event"),
            args.get("base"),
            args.get("head"),
        )?;
        println!("ci-gate: docs-only checks passed for {}", args.get("head"));
        return Ok(());
    }
    let event = args.get("event");
    if event == "schedule" && needs["select"]["outputs"]["schedule-idle"] == "true" {
        idle_schedule(&needs)?;
        println!("ci-gate: main already has full coverage of this commit");
        return Ok(());
    }
    let candidate = args.candidate()?;
    let workflow_base = env::var("CI_TREE_GUARD_BASE").unwrap_or_default();
    let workflow_head = env::var("CI_TREE_GUARD_HEAD").unwrap_or_default();
    let base = args.optional("base").unwrap_or(&workflow_base);
    let head = args.optional("head").unwrap_or(&workflow_head);
    if needs["select"]["result"] == "success" {
        let outputs = &needs["select"]["outputs"];
        check_guard_mode(root, event, base, head, outputs, candidate)?;
        if event == "merge_group" {
            check_queue_selection(root, base, head, outputs)?;
        }
        if event == "schedule"
            && (outputs["full"] != "true"
                || outputs["affected"] == "true"
                || outputs["rust-packages"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty())
                || claims_reuse(outputs))
        {
            return Err("select: a scheduled baseline requires fresh full coverage".into());
        }
    }
    let problems = problems(&needs, candidate, event);
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    if reused(&needs["select"]["outputs"]) {
        if env::var_os("GITHUB_ENV").is_none_or(|path| path.is_empty()) {
            return Err("GITHUB_ENV is required to record full-run reuse".into());
        }
        super::command::append("GITHUB_ENV", "CI_REUSED_FULL=true\n")?;
    }
    println!("ci-gate: ok");
    Ok(())
}

/// A scheduled run that selected nothing: the select job proved the coverage, and no job ran and failed.
fn idle_schedule(needs: &Value) -> Result<(), String> {
    let outputs = &needs["select"]["outputs"];
    if SUITES
        .into_iter()
        .chain(["full"])
        .any(|key| outputs[key] == "true")
    {
        return Err("select: an idle scheduled run cannot select a suite".into());
    }
    let problems = needs
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(job, state)| {
            state["result"] != "success" && (*job == "select" || state["result"] != "skipped")
        })
        .map(|(job, state)| failure(job, state))
        .collect::<Vec<_>>();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Full or selected merge runs must establish coverage in the current attempt.
fn claims_reuse(outputs: &Value) -> bool {
    outputs["tested"] == "true"
        || outputs["duplicate"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
}

/// Require every job flag and package that the comparison-base program selects for the range. The
/// workflow may select more: its selection is the union of the base program's and the candidate's.
fn check_queue_selection(
    root: &Path,
    base: &str,
    head: &str,
    outputs: &Value,
) -> Result<(), String> {
    let (selected, packages) = selection::queue(root, base, head);
    for (key, demanded) in selection::KEYS.into_iter().zip(selected) {
        match outputs[key].as_str() {
            Some("true") => {}
            Some("false") if !demanded => {}
            _ => {
                return Err(format!(
                    "select: {key} must be {demanded} for the merge-group range"
                ))
            }
        }
    }
    if outputs["affected"]
        .as_str()
        .is_some_and(|value| !value.is_empty())
    {
        return Err("select: affected must be empty for the merge-group archive".into());
    }
    // No package list means the whole workspace.
    let offered = outputs["rust-packages"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>();
    // A full run's receipt lets the scheduled baseline skip every suite.
    if outputs["full"] == "true" && !offered.is_empty() {
        return Err("select: a full selection cannot narrow rust-packages".into());
    }
    let covered = offered.is_empty()
        || (!packages.is_empty()
            && packages
                .iter()
                .all(|package| offered.contains(&package.as_str())));
    if selected[2] && !covered {
        return Err(
            "select: rust-packages lacks part of the merge-group dependency closure".into(),
        );
    }
    Ok(())
}

/// Verify live selection against the same pinned range, retaining legacy callers without coordinates.
fn check_guard_mode(
    root: &Path,
    event: &str,
    base: &str,
    head: &str,
    outputs: &Value,
    candidate: bool,
) -> Result<(), String> {
    let mode = outputs["tree-guard-mode"]
        .as_str()
        .filter(|mode| !mode.is_empty());
    let guarded_event = matches!(event, "pull_request" | "merge_group");
    if event == "merge_group" && claims_reuse(outputs) {
        return Err("select: a merge group cannot reuse previous test coverage".into());
    }
    if mode.is_none() && (!guarded_event || base.is_empty() || head.is_empty()) {
        return Ok(());
    }
    let expected = if reused(outputs) {
        "reused"
    } else {
        guards::mode(root, event, base, head, !candidate)
    };
    if mode != Some(expected) || (expected == "required" && outputs["pytest"] != "true") {
        return Err(format!(
            "select: tree-guard-mode {mode:?}, expected {expected} for {}",
            head
        ));
    }
    if expected == "required" && !base.is_empty() && outputs["base"] != base {
        return Err(format!(
            "select: tree guards used a different base from {}",
            base
        ));
    }
    Ok(())
}
