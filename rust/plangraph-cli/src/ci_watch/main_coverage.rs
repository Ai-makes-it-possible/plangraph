//! Aggregate the failed jobs of a full main run into one durable CI incident.
use super::{fix_key, logs, store_task, Github, Result, Task};
use crate::ci_select::evidence::main_baseline;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(super) const JOB: &str = "Main full coverage";

/// Recognize an explicitly requested full main run from this repository.
pub(crate) fn baseline(run: &Value, repo: &str) -> bool {
    run["head_repository"]["full_name"] == repo
        && run["repository"]["full_name"] == repo
        && run["repository"]["id"]
            .as_u64()
            .is_some_and(|id| main_baseline(run, id))
}

/// Use the same incident key across repeated scans and recovery reruns.
pub(super) fn key(repo: &str, run: u64) -> String {
    fix_key::fix_key(repo, "main", &format!("full-baseline:{run}"))
}

/// Diagnose one pinned attempt and file the single run-scoped Keeper incident.
#[allow(clippy::too_many_arguments)]
pub(super) fn record(
    gh: &mut impl Github,
    repo: &str,
    run: &Value,
    task_path: &Path,
    tasks: &mut BTreeMap<String, Task>,
    dry: bool,
    define: &mut impl FnMut(&mut Task) -> Result<bool>,
    output: &mut Vec<String>,
) -> Result<()> {
    if !super::failed(run) || run["status"] != "completed" {
        return Ok(());
    }
    let run_id = super::number(run, "id")?;
    let attempt = run["run_attempt"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or("invalid baseline attempt number")?;
    let sha = super::text(run, "head_sha")?;
    let key = key(repo, run_id);
    let old = tasks.get(&key);
    if old.is_some_and(|task| task.keeper_defined) {
        return Ok(());
    }
    let diagnosis = logs::diagnose_attempt(gh, run_id, attempt);
    let task = Task {
        key,
        head: "main".into(),
        pr: None,
        run_id,
        job: JOB.into(),
        test: format!("full run {run_id}"),
        excerpt: format!(
            "Full main run {run_id} attempt {attempt} failed on {sha}. Failing tests: {:?}. Jobs without named failures: {:?}. Incomplete diagnosis: {}.",
            diagnosis.tests, diagnosis.jobs_without_tests, diagnosis.incomplete
        ),
        priority: 10,
        keeper_defined: false,
        keeper_key: old.and_then(|task| task.keeper_key.clone()),
        sha: Some(sha.to_owned()),
        sightings: vec![],
    };
    output.push(fix_key::task_output(&task, old, dry)?);
    if !dry {
        store_task(task_path, tasks, task, define, output)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "main_coverage_tests.rs"]
mod tests;
