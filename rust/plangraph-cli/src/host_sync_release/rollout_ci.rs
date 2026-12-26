//! Hold rollout on the existing release marker until main has recovered full coverage.
use super::markers;
use crate::ci_select::evidence::{run_has_full, started};
use crate::ci_watch::{failed, github::Github, main_coverage::baseline};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path, process::Command, time::Duration};

const WORKFLOW: &str = ".github/workflows/tests.yml";
const PREFIX: &str = "held for full main CI: ";

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
struct Attempt {
    started: i64,
    run: u64,
    attempt: u64,
    head: String,
}

impl Attempt {
    /// Pin a baseline result to an immutable head and a particular attempt.
    fn read(row: &Value) -> Result<Self, String> {
        let head = row["head_sha"]
            .as_str()
            .filter(|sha| super::super::object_id(sha))
            .ok_or("invalid full CI head")?;
        let run = row["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or("invalid full CI run ID")?;
        let attempt = row["run_attempt"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or("invalid full CI attempt")?;
        let started = started(row)
            .ok_or("invalid full CI attempt start time")?
            .timestamp();
        Ok(Self {
            started,
            run,
            attempt,
            head: head.to_owned(),
        })
    }
}

/// Identify a CI hold without changing Keeper schema hold semantics.
pub(super) fn is_hold(marker: &str) -> bool {
    marker.starts_with(PREFIX)
}

/// Find every red baseline that lacks a later trusted full result covering its head.
fn unresolved<G: Github>(
    gh: &mut G,
    repo: &str,
    candidate: &str,
    mut red: Vec<Attempt>,
    mut contains: impl FnMut(&mut G, &str, &str) -> Result<bool, String>,
) -> Result<Vec<Attempt>, String> {
    let mut rows = Vec::new();
    let mut truncated = false;
    for event in ["schedule", "workflow_dispatch"] {
        let result = gh.value(&format!(
            "actions/workflows/tests.yml/runs?branch=main&event={event}&per_page=100"
        ))?;
        let listed = result["workflow_runs"]
            .as_array()
            .ok_or("missing full CI runs")?;
        let count = result["total_count"]
            .as_u64()
            .ok_or("missing full CI run count")?;
        if count < listed.len() as u64 || (count > listed.len() as u64 && listed.len() < 100) {
            return Err("incomplete full CI run listing".into());
        }
        truncated |= count > listed.len() as u64;
        for row in listed.iter().filter(|row| baseline(row, repo)) {
            rows.push((Attempt::read(row)?, row.clone()));
        }
    }
    if red.is_empty()
        && !truncated
        && !rows
            .iter()
            .any(|(attempt, row)| attempt.attempt > 1 || failed(row))
    {
        return Ok(red);
    }

    rows.sort_unstable_by(|(a, _), (b, _)| b.cmp(a));
    let mut receipts = BTreeMap::new();
    let mut green = Vec::new();
    for (attempt, row) in rows {
        if !contains(gh, &attempt.head, candidate)? {
            continue;
        }
        if covered(gh, &attempt, &green, &mut contains)? {
            // Earlier attempts of a run share its head and cannot postdate its latest attempt.
            continue;
        }
        if row["status"] == "completed" && row["conclusion"] == "success" {
            let statuses = match receipts.entry(attempt.head.clone()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => entry.insert(gh.page(
                    &format!("commits/{}/statuses?per_page=100", attempt.head),
                    None,
                )?),
            };
            if run_has_full(
                statuses,
                &row,
                &attempt.head,
                row["repository"]["id"].as_u64().unwrap_or(0),
            ) {
                let covers_candidate = attempt.head == candidate;
                green.push(attempt);
                if covers_candidate {
                    // Every remaining run on the candidate's ancestry predates this proof.
                    break;
                }
                continue;
            }
        }
        if row["status"] == "completed" && failed(&row) {
            red.push(attempt.clone());
        }
        for number in (1..attempt.attempt).rev() {
            let historical =
                gh.value(&format!("actions/runs/{}/attempts/{number}", attempt.run))?;
            let previous = Attempt::read(&historical)?;
            if previous.run != attempt.run
                || previous.attempt != number
                || previous.head != attempt.head
                || historical["status"] != "completed"
            {
                return Err("invalid full CI attempt history".into());
            }
            if failed(&historical) {
                red.push(previous);
            }
        }
    }

    let mut remaining = Vec::new();
    for failure in red {
        if !covered(gh, &failure, &green, &mut contains)? {
            remaining.push(failure);
        }
    }
    if truncated && green.is_empty() {
        return Err("full CI run history is truncated without a verified green baseline".into());
    }
    remaining.sort_unstable();
    remaining.dedup();
    Ok(remaining)
}

/// Only a later attempt on a covering commit can retire a failure.
fn covered<G: Github>(
    gh: &mut G,
    failure: &Attempt,
    green: &[Attempt],
    contains: &mut impl FnMut(&mut G, &str, &str) -> Result<bool, String>,
) -> Result<bool, String> {
    for success in green {
        let later = if success.run == failure.run {
            success.attempt > failure.attempt
        } else {
            success > failure
        };
        if later && contains(gh, &failure.head, &success.head)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Check local ancestry first, then compare on GitHub if an object is unavailable locally.
fn contains(gh: &mut impl Github, repo: &Path, base: &str, head: &str) -> Result<bool, String> {
    if base == head {
        return Ok(true);
    }
    let status = Command::new("git")
        .current_dir(repo)
        .args([
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            base,
            head,
        ])
        .output()
        .map_err(|error| error.to_string())?;
    match status.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => crate::ci_watch::github::contains_commit(gh, base, head),
    }
}

/// Match the existing clear-marker audit to the candidate and the exact hold it cleared.
fn excepted(shared: &Path, head: &str, marker: &str) -> Result<bool, String> {
    let prefix = format!("{head}.clear-");
    for entry in fs::read_dir(shared).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(&prefix) || !name.ends_with(".json") {
            continue;
        }
        if let Some(raw) = markers::read_marker(&entry.path())? {
            let audit: Value =
                serde_json::from_str(&raw).map_err(|_| "invalid rollout clear audit")?;
            if audit["head"] == head
                && audit["full_ci_hold"] == marker
                && audit["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.trim().is_empty())
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Apply the existing held marker before activation. Preview checks without writing release state.
pub(super) fn check(
    gh: &mut impl Github,
    repo: &Path,
    github_repo: &str,
    shared: &Path,
    head: &str,
    dry_run: bool,
) -> Result<(), String> {
    let path = shared.join(head).with_extension("held");
    let prior = markers::read_marker(&path)?;
    if prior.is_none() && !baseline_enabled(repo, head)? {
        return Ok(());
    }
    let prior = prior
        .as_deref()
        .map(|marker| {
            let payload = marker
                .strip_prefix(PREFIX)
                .ok_or("fleet has held this Keeper schema change")?;
            serde_json::from_str::<Vec<Attempt>>(payload)
                .or_else(|_| serde_json::from_str::<Attempt>(payload).map(|attempt| vec![attempt]))
                .map_err(|_| "invalid full CI hold")
        })
        .transpose()?
        .unwrap_or_default();
    let holds = crate::ci_watch::github::bounded(Duration::from_secs(40), || {
        unresolved(gh, github_repo, head, prior, |gh, base, tip| {
            contains(gh, repo, base, tip)
        })
    })?;
    if !holds.is_empty() {
        let payload = serde_json::to_string(&holds).map_err(|error| error.to_string())?;
        let marker = format!("{PREFIX}{payload}");
        if excepted(shared, head, &marker)? {
            if !dry_run {
                markers::remove_marker(&path)?;
            }
            return Ok(());
        }
        if !dry_run {
            crate::atomic::write(&path, marker.as_bytes()).map_err(|error| error.to_string())?;
        }
        let failures = holds
            .iter()
            .map(|hold| {
                format!(
                    "full CI run {} attempt {} failed on {}",
                    hold.run, hold.attempt, hold.head
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!("fleet held this release after {failures}"));
    }
    if !dry_run {
        markers::remove_marker(&path)?;
    }
    Ok(())
}

/// Enable the hold on revisions with the full baseline workflow protocol.
fn baseline_enabled(repo: &Path, head: &str) -> Result<bool, String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args([
            "--no-replace-objects",
            "grep",
            "-Fq",
            "'Main full coverage'",
            head,
            "--",
            WORKFLOW,
        ])
        .output()
        .map_err(|error| error.to_string())?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("could not read full CI workflow at {head}")),
    }
}

#[cfg(test)]
#[path = "rollout_ci_tests.rs"]
mod tests;
