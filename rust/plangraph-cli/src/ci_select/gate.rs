//! Evaluate GitHub's job results for an affected run or a full candidate.
use std::sync::LazyLock;
use std::{env, path::Path};

use regex::Regex;
use serde_json::Value;

use super::{args::Args, guards, selection::SUITES};

pub(super) use pg_worker_core::ci_docs_only::ALWAYS;
use pg_worker_core::ci_docs_only::{failure, verdict as docs_only_verdict};
const FOLLOWERS: [(&str, &str); 1] = [("rust-test", "rust")];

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

/// Return every required job whose result fails to establish coverage.
pub(super) fn problems(needs: &Value, require_full: bool) -> Vec<String> {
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
                local_full || outputs[job] != "false" || (required_guards && job == "pytest"),
            )
        }))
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
    let candidate = args.candidate()?;
    check_guard_mode(root, &args, &needs, candidate)?;
    let problems = problems(&needs, candidate);
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    if reused(&needs["select"]["outputs"]) {
        if env::var_os("GITHUB_ENV").is_none_or(|path| path.is_empty()) {
            return Err("GITHUB_ENV is required to record full-run reuse".into());
        }
        super::command::append("GITHUB_ENV", "CI_REUSED_FULL=true\n")?;
    }
    let proof = needs["select"]["outputs"]["evidence"]
        .as_str()
        .unwrap_or_default();
    if args.get("event") == "push" && proof.starts_with(super::evidence::MERGE_GROUP) {
        let line = format!("ci-gate: every suite is skipped; this commit passed in {proof}");
        println!("{line}");
        if env::var_os("GITHUB_STEP_SUMMARY").is_some_and(|path| !path.is_empty()) {
            super::command::append("GITHUB_STEP_SUMMARY", &format!("{line}\n"))?;
        }
    }
    println!("ci-gate: ok");
    Ok(())
}

/// Verify live selection against the same pinned range, retaining legacy callers without coordinates.
fn check_guard_mode(
    root: &Path,
    args: &Args<'_>,
    needs: &Value,
    candidate: bool,
) -> Result<(), String> {
    if needs["select"]["result"] != "success" {
        return Ok(());
    }
    let outputs = &needs["select"]["outputs"];
    let mode = outputs["tree-guard-mode"]
        .as_str()
        .filter(|mode| !mode.is_empty());
    let guarded_event = matches!(args.get("event"), "pull_request" | "merge_group");
    if args.get("event") == "merge_group"
        && (reused(outputs)
            || outputs["tested"] == "true"
            || outputs["duplicate"]
                .as_str()
                .is_some_and(|value| !value.is_empty()))
    {
        return Err("select: a merge group cannot reuse previous test coverage".into());
    }
    let workflow_base = env::var("CI_TREE_GUARD_BASE").unwrap_or_default();
    let workflow_head = env::var("CI_TREE_GUARD_HEAD").unwrap_or_default();
    let base = if args.has("base") {
        args.get("base")
    } else {
        &workflow_base
    };
    let head = if args.has("head") {
        args.get("head")
    } else {
        &workflow_head
    };
    if mode.is_none() && (!guarded_event || base.is_empty() || head.is_empty()) {
        return Ok(());
    }
    let expected = if reused(outputs) {
        "reused"
    } else {
        guards::mode(root, args.get("event"), base, head, !candidate)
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
