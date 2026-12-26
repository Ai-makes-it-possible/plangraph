//! Aggregate the failed jobs of a full main run into one durable CI incident.
use super::{fix_key, main_freeze::Diagnosis, store_task, Github, Result, Task};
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

/// Find the existing incident for this run, including sightings of the same failure.
pub(super) fn for_run<'a>(
    repo: &str,
    run: u64,
    tasks: &'a BTreeMap<String, Task>,
) -> Option<&'a Task> {
    tasks.get(&key(repo, run)).or_else(|| {
        tasks.values().find(|task| {
            belongs(repo, task)
                && (task.run_id == run
                    || task.sightings.iter().any(|sighting| sighting.run_id == run))
        })
    })
}

/// Recognize a baseline incident owned by this repository, including earlier rows.
pub(super) fn belongs(repo: &str, task: &Task) -> bool {
    task.job == JOB
        && task.head == "main"
        && task.pr.is_none()
        && task
            .test
            .strip_prefix("full run ")
            .and_then(|id| id.parse().ok())
            .is_some_and(|first| task.key == key(repo, first))
}

/// Confirm that a completed full main run has trusted coverage before treating it as recovery.
pub(super) fn verified_green(gh: &mut impl Github, run: &Value) -> Result<bool> {
    if run["status"] != "completed" || run["conclusion"] != "success" {
        return Ok(false);
    }
    let head = super::text(run, "head_sha")?;
    if !pg_worker_core::ci_docs_only::is_full_sha(head) {
        return Err("invalid baseline head".into());
    }
    let statuses = gh.page(&format!("commits/{head}/statuses?per_page=100"), None)?;
    Ok(crate::ci_select::evidence::run_has_full(
        &statuses,
        run,
        head,
        run["repository"]["id"].as_u64().unwrap_or_default(),
    ))
}

/// Retire incidents whose most recent sighting is covered by a verified recovery.
#[allow(clippy::too_many_arguments)]
pub(super) fn close_recovered(
    gh: &mut impl Github,
    repo: &str,
    run: &Value,
    path: &Path,
    tasks: &mut BTreeMap<String, Task>,
    dry: bool,
    close: &mut impl FnMut(&str) -> Result<bool>,
    output: &mut Vec<String>,
) -> Result<()> {
    let run_id = super::number(run, "id")?;
    let head = super::text(run, "head_sha")?;
    let mut closed = Vec::new();
    for task in tasks
        .values()
        .filter(|task| belongs(repo, task) && task.run_id <= run_id)
    {
        let latest = task
            .sha
            .as_deref()
            .filter(|sha| pg_worker_core::ci_docs_only::is_full_sha(sha));
        let covered = match latest {
            Some(sha) => super::github::contains_commit(gh, sha, head),
            None => Ok(task.run_id == run_id),
        };
        let keeper_key = task.keeper_key.as_deref().unwrap_or(&task.key);
        match covered.and_then(|covered| {
            if covered && !dry {
                close(keeper_key)
            } else {
                Ok(false)
            }
        }) {
            Ok(true) => {
                output.push(format!("closed fix task {}", task.key));
                closed.push(task.key.clone());
            }
            Ok(false) => (),
            Err(error) => output.push(format!(
                "close pending: {}: {}",
                task.key,
                super::logs::scrub(&error)
            )),
        }
    }
    if !closed.is_empty() {
        super::update_tasks(path, |rows| {
            for key in closed {
                rows.remove(&key);
                tasks.remove(&key);
            }
        })?;
    }
    Ok(())
}

/// Deliver one incident for a diagnosis, or extend the sightings of its existing open incident.
#[allow(clippy::too_many_arguments)]
pub(super) fn record(
    repo: &str,
    run: &Value,
    mut diagnosis: Diagnosis,
    task_path: &Path,
    tasks: &mut BTreeMap<String, Task>,
    dry: bool,
    define: &mut impl FnMut(&mut Task) -> Result<bool>,
    output: &mut Vec<String>,
) -> Result<()> {
    let run_id = super::number(run, "id")?;
    let attempt = super::number(run, "run_attempt")?;
    let sha = super::text(run, "head_sha")?;
    diagnosis.tests.sort_unstable();
    diagnosis.tests.dedup();
    diagnosis.jobs_without_tests.sort_unstable();
    diagnosis.jobs_without_tests.dedup();
    let signature = format!(
        "Failing tests: {:?}. Jobs without named failures: {:?}.",
        diagnosis.tests, diagnosis.jobs_without_tests
    );
    let old = for_run(repo, run_id, tasks).or_else(|| {
        tasks
            .values()
            .find(|task| belongs(repo, task) && task.excerpt.lines().nth(1) == Some(&signature))
    });
    let task_key = old.map_or_else(|| key(repo, run_id), |task| task.key.clone());
    let excerpt = format!(
        "Full main run {run_id} attempt {attempt} failed. Complete job logs: https://github.com/{repo}/actions/runs/{run_id}/attempts/{attempt}{}\n{signature}",
        if signature.chars().count() > 1200 { " (complete test list in the local task ledger)" } else { "" },
    );
    if old.is_some_and(|old| old.run_id == run_id && old.keeper_defined && old.excerpt == excerpt) {
        return Ok(());
    }
    let mut task = Task {
        key: task_key,
        head: "main".into(),
        pr: None,
        run_id,
        job: JOB.into(),
        test: old.map_or_else(|| format!("full run {run_id}"), |task| task.test.clone()),
        excerpt,
        priority: 10,
        keeper_defined: old.is_some_and(|task| task.keeper_defined),
        keeper_key: old.and_then(|task| task.keeper_key.clone()),
        sha: Some(sha.to_owned()),
        sightings: vec![],
    };
    fix_key::add_sighting(&mut task, old);
    output.push(fix_key::task_output(&task, old, dry)?);
    if !dry {
        store_task(task_path, tasks, task, define, output)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "main_coverage_tests.rs"]
mod tests;
