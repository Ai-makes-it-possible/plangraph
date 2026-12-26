//! Hold rollout on the existing release marker until main has recovered full coverage.
use super::{git, markers};
use crate::ci_select::evidence::{run_has_full, started};
use crate::ci_watch::{failed, github::Github, main_coverage::baseline};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path, process::Command, time::Duration};

const CAPABILITY: &str =
    "capabilities.d/MAIN-GETS-A-FULL-RUN-EVERY-DAY-AND-AFTER-NARROWED-MERGES.toml";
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

/// Find a red baseline that still lacks a later trusted full result covering its head.
fn unresolved(
    gh: &mut impl Github,
    repo: &str,
    candidate: &str,
    prior: Option<Attempt>,
    mut contains: impl FnMut(&str, &str) -> Result<bool, String>,
) -> Result<Option<Attempt>, String> {
    let mut red: Vec<_> = prior.into_iter().collect();
    let mut green = Vec::new();
    let mut truncated = false;
    for event in ["schedule", "workflow_dispatch"] {
        let result = gh.value(&format!(
            "actions/workflows/tests.yml/runs?branch=main&event={event}&per_page=100"
        ))?;
        let rows = result["workflow_runs"]
            .as_array()
            .ok_or("missing full CI runs")?;
        let count = result["total_count"]
            .as_u64()
            .ok_or("missing full CI run count")?;
        if count < rows.len() as u64 || (count > rows.len() as u64 && rows.len() < 100) {
            return Err("incomplete full CI run listing".into());
        }
        truncated |= count > rows.len() as u64;
        for row in rows.iter().filter(|row| baseline(row, repo)) {
            let attempt = Attempt::read(row)?;
            if failed(row) || (row["status"] != "completed" && attempt.attempt > 1) {
                if contains(&attempt.head, candidate)? {
                    red.push(attempt);
                }
            } else if row["status"] == "completed" && row["conclusion"] == "success" {
                green.push((attempt, row.clone()));
            }
        }
    }
    if red.is_empty() && !truncated {
        return Ok(None);
    }

    red.sort_unstable();
    red.dedup();
    green.sort_unstable_by(|(a, _), (b, _)| b.cmp(a));
    let mut receipts = BTreeMap::new();
    for (attempt, row) in green {
        if !contains(&attempt.head, candidate)? {
            continue;
        }
        let statuses = match receipts.entry(attempt.head.clone()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(gh.page(
                &format!("commits/{}/statuses?per_page=100", attempt.head),
                None,
            )?),
        };
        if !run_has_full(
            statuses,
            &row,
            &attempt.head,
            row["repository"]["id"].as_u64().unwrap_or(0),
        ) {
            continue;
        }
        let mut remaining = Vec::new();
        for failure in red {
            if attempt <= failure || !contains(&failure.head, &attempt.head)? {
                remaining.push(failure);
            }
        }
        red = remaining;
        if red.is_empty() {
            return Ok(None);
        }
    }
    if let Some(failure) = red.pop() {
        return Ok(Some(failure));
    }
    Err("full CI run history is truncated without a verified green baseline".into())
}

/// Read the ancestry of the candidate and the pinned baseline from the local Git objects.
fn contains(repo: &Path, base: &str, head: &str) -> Result<bool, String> {
    let status = Command::new("git")
        .current_dir(repo)
        .args([
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            base,
            head,
        ])
        .status()
        .map_err(|error| error.to_string())?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("could not check full CI ancestry {base} to {head}")),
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
    if prior.is_none()
        && git(
            repo,
            &["--no-replace-objects", "ls-tree", head, "--", CAPABILITY],
        )
        .map_err(|error| error.to_string())?
        .is_empty()
    {
        return Ok(());
    }
    let prior = prior
        .as_deref()
        .map(|marker| {
            let payload = marker
                .strip_prefix(PREFIX)
                .ok_or("fleet has held this Keeper schema change")?;
            serde_json::from_str(payload).map_err(|_| "invalid full CI hold")
        })
        .transpose()?;
    let hold = crate::ci_watch::github::bounded(Duration::from_secs(40), || {
        unresolved(gh, github_repo, head, prior, |base, tip| {
            contains(repo, base, tip)
        })
    })?;
    if let Some(hold) = hold {
        let payload = serde_json::to_string(&hold).map_err(|error| error.to_string())?;
        let marker = format!("{PREFIX}{payload}");
        if excepted(shared, head, &marker)? {
            return Ok(());
        }
        if !dry_run {
            crate::atomic::write(&path, marker.as_bytes()).map_err(|error| error.to_string())?;
        }
        return Err(format!(
            "fleet held this release after full CI run {} attempt {} failed on {}",
            hold.run, hold.attempt, hold.head
        ));
    }
    if !dry_run {
        markers::remove_marker(&path)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "rollout_ci_tests.rs"]
mod tests;
