//! Cancel merge runs whose queue branch GitHub has already deleted.
#[cfg(test)]
#[path = "queue_runs_tests.rs"]
mod tests;

use super::{
    github::{self, Github},
    read, save, Result,
};
use crate::atomic;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::{Duration, Instant},
};

/// The queue branches of `main`, the only branch whose queue entries are read.
const BRANCHES: &str = "gh-readonly-queue/main/";
/// The two readings of a run lie at least a minute apart.
const APART: Duration = Duration::from_secs(61);
/// The most that one reading, or one cancel, may take.
const REQUESTS: Duration = Duration::from_secs(60);
/// Seconds before a cancel that got no answer is sent again.
const AGAIN: i64 = 600;

/// Cancels sent for one repository: `None` once GitHub accepted it, else when it went unanswered.
type Sent = BTreeMap<u64, Option<i64>>;
/// The cancels of every repository that shares the state folder.
type Receipts = BTreeMap<String, Sent>;

/// Read the receipts, joining stored spellings of one repository's name: an accepted cancel wins,
/// else the later send.
fn stored(ledger: &Path) -> Result<Receipts> {
    let mut joined = Receipts::new();
    for (repo, sent) in read::<Receipts>(ledger)? {
        let into = joined.entry(repo.to_ascii_lowercase()).or_default();
        for (id, at) in sent {
            let held = into.entry(id).or_insert(at);
            *held = held.zip(at).map(|(a, b)| a.max(b));
        }
    }
    Ok(joined)
}

/// Whether this run needs no request now: its cancel was accepted, or sent too recently to repeat.
fn settled(sent: &Sent, id: u64, now: i64) -> bool {
    sent.get(&id)
        .is_some_and(|sent| sent.is_none_or(|at| now - at < AGAIN))
}

/// A running merge run with neither its queue branch nor a queue entry for its commit.
struct Orphan {
    pr: u64,
    created: Option<i64>,
}

/// One reading of GitHub: the orphans, and every merge run still listed as running.
struct Reading {
    orphans: BTreeMap<u64, Orphan>,
    listed: BTreeSet<u64>,
}

/// Read the runs before the branches, so a listed run's branch was made before the branch list.
fn reading(gh: &mut impl Github, repo: &str) -> Result<Reading> {
    let mut running = Vec::new();
    for status in ["queued", "in_progress"] {
        running.extend(gh.pages(
            &format!("actions/runs?event=merge_group&status={status}&per_page=100"),
            Some("workflow_runs"),
        )?);
    }
    let mut listed = BTreeSet::new();
    let mut queued = Vec::new();
    for run in &running {
        let Some(id) = run["id"].as_u64() else {
            continue;
        };
        listed.insert(id);
        let branch = run["head_branch"].as_str().unwrap_or_default();
        let pr = branch
            .strip_prefix(BRANCHES)
            .and_then(|rest| rest.strip_prefix("pr-")?.split('-').next()?.parse().ok());
        if let (Some(pr), Some(sha), "merge_group") = (
            pr,
            run["head_sha"].as_str(),
            run["event"].as_str().unwrap_or_default(),
        ) {
            queued.push((id, pr, branch, sha, run));
        }
    }
    let mut orphans = BTreeMap::new();
    if !queued.is_empty() {
        let branches: BTreeSet<String> = gh
            .pages(&format!("git/matching-refs/heads/{BRANCHES}"), None)?
            .iter()
            .map(|row| {
                row["ref"]
                    .as_str()
                    .and_then(|name| name.strip_prefix("refs/heads/"))
                    .map(str::to_owned)
                    .ok_or_else(|| "unexpected branch list".to_owned())
            })
            .collect::<Result<_>>()?;
        queued.retain(|(_, _, branch, _, _)| !branches.contains(*branch));
        if !queued.is_empty() {
            let commits = crate::pull_requests::merge_queue_commits(gh, repo)?;
            for (id, pr, _, sha, run) in queued {
                if !commits.contains(sha) {
                    let created = run["created_at"]
                        .as_str()
                        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                        .map(|at| at.timestamp());
                    orphans.insert(id, Orphan { pr, created });
                }
            }
        }
    }
    Ok(Reading { orphans, listed })
}

/// One pass over the running merge runs: name, and unless `dry` cancel, those gone twice.
/// A reading that fails changes nothing.
pub(super) fn cancel_gone(
    gh: &mut impl Github,
    repo: &str,
    dir: &Path,
    dry: bool,
    now: i64,
    wait: impl FnOnce(Duration),
) -> Vec<String> {
    let mut rows = Vec::new();
    if let Err(error) = pass(gh, repo, dir, dry, now, wait, &mut rows) {
        rows.push(format!("merge runs left alone: {error}"));
    }
    rows
}

/// Read twice, then cancel each run once, writing each cancel to `dir` before it is sent.
fn pass(
    gh: &mut impl Github,
    repo: &str,
    dir: &Path,
    dry: bool,
    now: i64,
    wait: impl FnOnce(Duration),
    rows: &mut Vec<String>,
) -> Result<()> {
    let started = Instant::now();
    let ledger = dir.join("cancelled-queue-runs.json");
    // Checkouts may spell one GitHub repository with different letter case.
    let key = repo.to_ascii_lowercase();
    let first = github::bounded(REQUESTS, || reading(gh, repo))?;
    let sent = stored(&ledger)?.remove(&key).unwrap_or_default();
    if first.orphans.keys().all(|id| settled(&sent, *id, now)) {
        return Ok(());
    }
    wait(APART);
    let second = github::bounded(REQUESTS, || reading(gh, repo))?;
    // Dry runs do not create even a lock file or directory.
    let _lock = if dry {
        None
    } else {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        Some(atomic::lock(&ledger).map_err(|e| e.to_string())?)
    };
    let mut receipts = stored(&ledger)?;
    let mut sent = receipts.remove(&key).unwrap_or_default();
    sent.retain(|id, _| second.listed.contains(id));
    let mut keep = |sent: &Sent| {
        receipts.insert(key.clone(), sent.clone());
        save(&ledger, &receipts)
    };
    for (id, run) in &second.orphans {
        if settled(&sent, *id, now) || !first.orphans.contains_key(id) {
            continue;
        }
        let age = run.created.map_or_else(
            || "an unknown time".into(),
            |created| format!("{} min", (now - created).max(0) / 60),
        );
        let line = format!(
            "merge run {id} of pull request #{} after {age}: \
             its queue branch and queue entry are gone",
            run.pr
        );
        if dry {
            rows.push(format!("would cancel {line}"));
            continue;
        }
        // Written first, so a lost reply or a killed pass is not sent again at once.
        sent.insert(*id, Some(now + started.elapsed().as_secs() as i64));
        keep(&sent)?;
        match github::bounded(REQUESTS, || gh.run_verb(*id, "cancel")) {
            Ok(()) => {
                rows.push(format!("cancelled {line}"));
                sent.insert(*id, None);
            }
            Err(error) => {
                rows.push(format!("cancel of merge run {id} failed: {error}"));
                if error.starts_with("refused:") {
                    sent.remove(id);
                }
            }
        }
        keep(&sent)?;
    }
    Ok(())
}
