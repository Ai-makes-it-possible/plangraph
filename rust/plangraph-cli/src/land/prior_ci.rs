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

mod forge;
mod replay;

pub(super) use forge::{attempt_jobs, query};

/// Where one replayed check runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Platform {
    Linux,
    Windows,
}

/// One check the replay executed on the candidate, with its result.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Replayed {
    platform: Platform,
    check: replay::Check,
    passed: bool,
}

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
    checks: Vec<Replayed>,
}

type Open = Vec<(Red, Vec<Value>)>;

/// The receipt that a pass of exactly these attempts on `head` must hold.
fn receipt(branch: &str, head: &str, open: &Open) -> Receipt {
    Receipt {
        version: 2,
        branch: branch.into(),
        head: head.into(),
        failed: open.iter().map(|(red, _)| red.clone()).collect(),
        checks: Vec::new(),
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

/// Match the full candidate and attempt identity, and require passing results for failed jobs.
fn require_receipt(expected: &Receipt, found: Option<&Receipt>) -> Result<(), String> {
    let replayable = expected.failed.iter().any(|red| !red.jobs.is_empty());
    if found.is_some_and(|found| {
        let identity = Receipt {
            checks: Vec::new(),
            ..found.clone()
        };
        identity == *expected
            && (!replayable || !found.checks.is_empty())
            && found.checks.iter().all(|check| check.passed)
    }) {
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

/// Every failed job of this repository's branch that no later successful attempt ran and passed,
/// newest first. An attempt that failed before any job did counts only when no job is red and no
/// later attempt succeeded.
fn unresolved(gh: &mut impl Github, slug: &str, branch: &str) -> Result<Open, String> {
    let runs = forge::tests_runs(gh, branch)?;
    let mut open = Open::new();
    let mut jobless = None;
    // Jobs of newer successful attempts are read only once an older red needs them.
    let mut unread = Vec::new();
    let mut passed = BTreeSet::new();
    let mut succeeded = false;
    for run in runs {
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
                Some("success") => {
                    succeeded = true;
                    unread.push((id, number, jobs.take().filter(|_| number == attempt)));
                    continue;
                }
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
            let failed_before_jobs = red.is_empty();
            if !failed_before_jobs {
                for (id, number, rows) in unread.drain(..) {
                    let rows = match rows {
                        Some(rows) => rows,
                        None => attempt_jobs(gh, id, number)?,
                    };
                    passed.extend(
                        rows.iter()
                            .filter(|job| job["conclusion"] == "success")
                            .filter_map(|job| job["name"].as_str().map(str::to_owned)),
                    );
                }
                red.retain(|job| {
                    !job["name"]
                        .as_str()
                        .is_some_and(|name| passed.contains(name))
                });
            }
            let attempt = Red {
                failed_head: failed_head.into(),
                run: id,
                attempt: number,
                jobs: red.iter().map(|job| job["id"].as_u64().unwrap()).collect(),
            };
            if !red.is_empty() {
                open.push((attempt, red));
            } else if failed_before_jobs && !succeeded {
                jobless.get_or_insert((attempt, red));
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
    require_with(&mut gh, &slug, &path, branch, head)
}

/// Admit `head` only with a stored pass for everything the history still holds open.
fn require_with(
    gh: &mut impl Github,
    slug: &str,
    path: &Path,
    branch: &str,
    head: &str,
) -> Result<(), String> {
    let open = unresolved(gh, slug, branch)?;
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
    record_with(&mut gh, &slug, &path, branch, head, |gh, open| {
        let checkout = git::Checkout::new(repo, head)?;
        replay::run(gh, head, open, checkout.path(), python)
    })
}

/// Write the receipt only after `replay` passed and the history stayed the same.
fn record_with<G: Github>(
    gh: &mut G,
    slug: &str,
    path: &Path,
    branch: &str,
    head: &str,
    replay: impl FnOnce(&mut G, &Open) -> Result<Vec<Replayed>, String>,
) -> Result<Vec<String>, String> {
    let open = unresolved(gh, slug, branch)?;
    if open.is_empty() {
        return Ok(vec![format!(
            "prior CI: no outstanding Tests failure on {branch}"
        )]);
    }
    let mut receipt = receipt(branch, head, &open);
    let detail = if open.iter().all(|(_, jobs)| jobs.is_empty()) {
        " (no failed jobs to replay)"
    } else {
        receipt.checks = replay(gh, &open)?;
        ""
    };
    if self::receipt(branch, head, &unresolved(gh, slug, branch)?).failed != receipt.failed {
        return Err("prior CI: the Tests history changed during the replay; run it again".into());
    }
    atomic_write_private(
        path,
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
