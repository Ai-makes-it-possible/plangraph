//! Refuse a new CI run until the previous Tests failures pass on the candidate.

use super::git;
use crate::ci_watch::github::{self, Gh, Github};
use pg_worker_core::run::record_io::atomic_write_private;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

mod forge;
mod history;
mod replay;

pub(super) use forge::{attempt_jobs, query};
use history::unresolved;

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

/// Receipts of an earlier version were written under weaker replay rules and do not count.
const VERSION: u32 = 3;

/// The pass recorded for one candidate and every attempt it answers.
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
        version: VERSION,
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
        let stored: Option<Value> = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        if stored.as_ref().is_some_and(|old| old["version"] != VERSION) {
            return Err(format!(
                "prior CI: the receipt for {head} has an earlier version, written under weaker replay rules, and does not count; run plangraph land-train replay-prior-ci --repo . --branch {branch} --head {head} again"
            ));
        }
        let found = stored.and_then(|stored| serde_json::from_value(stored).ok());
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
