//! Refuse a new CI run until the previous Tests failures pass on the candidate.

use super::git;
use crate::ci_watch::github::{self, Gh, Github};
use pg_worker_core::run::record_io::atomic_write_private;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

mod replay;

/// One earlier red attempt that still has to pass on the candidate.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Red {
    failed_head: String,
    run: u64,
    attempt: u64,
    jobs: Vec<u64>,
}

/// The pass recorded for one candidate and every attempt it answers. Older forms do not parse.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Receipt {
    version: u32,
    branch: String,
    head: String,
    failed: Vec<Red>,
}

type Open = Vec<(Red, Vec<Value>)>;

/// The receipt that a pass of exactly these attempts on `head` must hold.
fn receipt(branch: &str, head: &str, open: &Open) -> Receipt {
    Receipt {
        version: 2,
        branch: branch.into(),
        head: head.into(),
        failed: open.iter().map(|(red, _)| red.clone()).collect(),
    }
}

/// Name every open attempt for a message.
fn attempts(receipt: &Receipt) -> String {
    let names: Vec<String> = receipt
        .failed
        .iter()
        .map(|red| format!("{} attempt {}", red.run, red.attempt))
        .collect();
    names.join(", ")
}

/// Match the full candidate and attempt identity, including the complete set of failed jobs.
fn require_receipt(expected: &Receipt, found: Option<&Receipt>) -> Result<(), String> {
    if found == Some(expected) {
        return Ok(());
    }
    let jobs: Vec<u64> = expected
        .failed
        .iter()
        .flat_map(|red| red.jobs.iter().copied())
        .collect();
    Err(format!(
        "prior CI: {} failed jobs {jobs:?} on {}; run plangraph land-train replay-prior-ci --repo . --branch {} --head {} before starting full CI",
        attempts(expected), expected.branch, expected.branch, expected.head
    ))
}

/// Read every job in an exact attempt, checking the forge's count and unique IDs.
pub(super) fn attempt_jobs(
    gh: &mut impl Github,
    run: u64,
    attempt: u64,
) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    let mut ids = BTreeSet::new();
    let mut expected = None;
    for page in 1..=100 {
        let value = gh.value(&format!(
            "actions/runs/{run}/attempts/{attempt}/jobs?per_page=100&page={page}"
        ))?;
        let count = value["total_count"]
            .as_u64()
            .ok_or("missing attempt job count")?;
        if *expected.get_or_insert(count) != count {
            return Err("inconsistent attempt job count".into());
        }
        let batch = value["jobs"].as_array().ok_or("missing attempt job rows")?;
        for row in batch {
            if row["run_id"] != run || row["run_attempt"] != attempt {
                return Err("attempt job identity mismatch".into());
            }
            let id = row["id"]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or("missing job ID")?;
            if !ids.insert(id) {
                return Err("duplicate attempt job ID".into());
            }
        }
        rows.extend(batch.iter().cloned());
        if rows.len() as u64 == count {
            return Ok(rows);
        }
        if rows.len() as u64 > count || batch.len() < 100 {
            break;
        }
    }
    Err("incomplete attempt job rows".into())
}

/// Encode branch names as one API query value.
pub(super) fn query(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// Every red attempt of this repository's branch since its last successful one, newest first. An
/// attempt that failed before any job did counts only when no job is red anywhere.
fn unresolved(gh: &mut impl Github, slug: &str, branch: &str) -> Result<Open, String> {
    let runs = gh.pages(
        &format!(
            "actions/workflows/tests.yml/runs?branch={}&per_page=100",
            query(branch)
        ),
        Some("workflow_runs"),
    )?;
    let mut open = Open::new();
    let mut jobless = None;
    'history: for run in runs {
        if run["head_branch"] != branch
            || !run["head_repository"]["full_name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(slug))
        {
            continue;
        }
        let identity = |key| {
            run[key]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or("invalid Tests attempt identity")
        };
        let id = identity("id")?;
        let attempt = identity("run_attempt")?;
        let failed_head = run["head_sha"]
            .as_str()
            .filter(|sha| super::chain::full_sha(sha))
            .ok_or("invalid Tests head identity")?;
        let mut jobs = None;
        if crate::wait_ci::verified_non_test_run(
            id,
            Some(attempt),
            &run["event"],
            &run["display_title"],
            |_| {
                let rows = attempt_jobs(gh, id, attempt)?;
                let result = serde_json::json!({"total_count": rows.len(), "jobs": rows});
                jobs = Some(rows);
                Ok(result)
            },
        )? {
            continue;
        }
        for number in (1..=attempt).rev() {
            let prior;
            let row = if number == attempt {
                &run
            } else {
                prior = gh.value(&format!("actions/runs/{id}/attempts/{number}"))?;
                if prior["id"] != id
                    || prior["run_attempt"] != number
                    || prior["head_sha"] != failed_head
                    || prior["head_branch"] != branch
                {
                    return Err(format!("prior CI: mismatched run {id} attempt {number}"));
                }
                &prior
            };
            match row["conclusion"].as_str() {
                Some("success") => break 'history,
                Some("failure" | "timed_out" | "startup_failure" | "action_required") => {}
                Some("cancelled" | "skipped" | "neutral" | "stale") => continue,
                None if number == attempt
                    && matches!(
                        row["status"].as_str(),
                        Some("queued" | "in_progress" | "requested" | "waiting" | "pending")
                    ) =>
                {
                    continue
                }
                _ => {
                    return Err(format!(
                        "prior CI: unexpected conclusion for run {id} attempt {number}"
                    ))
                }
            }
            let jobs = match jobs.take().filter(|_| number == attempt) {
                Some(rows) => rows,
                None => attempt_jobs(gh, id, number)?,
            };
            let mut red: Vec<_> = jobs
                .into_iter()
                .filter(|job| {
                    !matches!(
                        job["conclusion"].as_str(),
                        Some("success" | "skipped" | "neutral")
                    )
                })
                .collect();
            red.sort_by_key(|job| job["id"].as_u64());
            let attempt = Red {
                failed_head: failed_head.into(),
                run: id,
                attempt: number,
                jobs: red.iter().map(|job| job["id"].as_u64().unwrap()).collect(),
            };
            if red.is_empty() {
                jobless.get_or_insert((attempt, red));
            } else {
                open.push((attempt, red));
            }
        }
    }
    if open.is_empty() {
        open.extend(jobless);
    }
    Ok(open)
}

/// Resolve the candidate and derive its private receipt path in the common Git directory.
fn inputs(repo: &Path, branch: &str, head: &str) -> Result<(Gh, PathBuf), String> {
    git::out(repo, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    if !super::chain::full_sha(head) {
        return Err("prior CI: head must be an exact commit ID".into());
    }
    let remote = git::out(repo, &["remote", "get-url", "origin"])?;
    let gh = Gh {
        repo: github::repository(&remote)?,
    };
    let common = git::out(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let key = format!("{:x}", Sha256::digest(format!("{}/{}", gh.repo, branch)));
    let path = PathBuf::from(common)
        .join("plangraph/prior-ci")
        .join(key)
        .join(head);
    Ok((gh, path))
}

/// Check the current forge history against the locally recorded exact-head pass.
pub fn require(repo: &Path, branch: &str, head: &str) -> Result<(), String> {
    // Only repositories governed by the Plangraph Tests workflow have this history.
    if ![head, super::chain::MAIN_REF].iter().any(|rev| {
        git::out(
            repo,
            &[
                "cat-file",
                "-t",
                &format!("{rev}:.github/workflows/tests.yml"),
            ],
        )
        .is_ok()
    }) {
        return Ok(());
    }
    let (mut gh, path) = inputs(repo, branch, head)?;
    let slug = gh.repo.clone();
    let open = unresolved(&mut gh, &slug, branch)?;
    if !open.is_empty() {
        let expected = receipt(branch, head, &open);
        let found = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        require_receipt(&expected, found.as_ref())?;
    }
    Ok(())
}

/// Replay every open red against an isolated candidate and publish the receipt atomically.
pub(super) fn record(
    repo: &Path,
    branch: &str,
    head: &str,
    python: &dyn Fn() -> std::process::Command,
) -> Result<Vec<String>, String> {
    let (mut gh, path) = inputs(repo, branch, head)?;
    let slug = gh.repo.clone();
    let open = unresolved(&mut gh, &slug, branch)?;
    if open.is_empty() {
        return Ok(vec![format!(
            "prior CI: no outstanding Tests failure on {branch}"
        )]);
    }
    let receipt = receipt(branch, head, &open);
    let detail = if open.iter().all(|(_, jobs)| jobs.is_empty()) {
        " (no failed jobs to replay)"
    } else {
        let checkout = git::Checkout::new(repo, head)?;
        replay::run(&mut gh, head, &open, checkout.path(), python)?;
        ""
    };
    if self::receipt(branch, head, &unresolved(&mut gh, &slug, branch)?) != receipt {
        return Err("prior CI: the Tests history changed during the replay; run it again".into());
    }
    atomic_write_private(
        &path,
        &serde_json::to_vec(&receipt).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("write prior CI receipt: {error}"))?;
    Ok(vec![format!(
        "prior CI receipt {} for {head}{detail}",
        attempts(&receipt)
    )])
}

pub(super) use replay::windows_cli;

#[cfg(test)]
#[path = "prior_ci_tests.rs"]
mod tests;
