//! Select with completed run evidence bound to a head or tree.
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::dispatch::{workflow_path, WORKFLOW};

static LAND_AUTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\Aattempt \S+ evidence run ([0-9]+) attempt ([0-9]+)\z").unwrap()
});
static CI_FULL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\Arun ([0-9]+) attempt ([0-9]+) tree ([0-9a-f]{40})\z").unwrap());
static TRAIN_CI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A([0-9a-f]{40}) pr ([1-9][0-9]*) run ([1-9][0-9]*) attempt ([1-9][0-9]*)\z")
        .unwrap()
});

/// Select the newest recorded GitHub status in a context by its numeric ID.
fn newest<'a>(statuses: &'a [Value], context: &str) -> Option<&'a Value> {
    statuses
        .iter()
        .filter(|value| value["context"] == context)
        .fold(None, |best: Option<&Value>, current| {
            let id = |value: &Value| value["id"].as_u64().unwrap_or_default();
            if best.is_none_or(|best| id(current) > id(best)) {
                Some(current)
            } else {
                best
            }
        })
}

/// Require matching trusted authorization and successful full evidence for a pushed commit.
pub(super) fn landing(statuses: &[Value], tree: &str, creator_id: u64) -> Option<String> {
    if creator_id == 0 || tree.is_empty() {
        return None;
    }
    let auth = newest(statuses, "land-auth")?;
    let full = newest(statuses, "ci-full")?;
    if auth["state"] != "success"
        || full["state"] != "success"
        || auth["creator"]["id"].as_u64() != Some(creator_id)
    {
        return None;
    }
    let auth = LAND_AUTH.captures(auth["description"].as_str()?)?;
    let full = CI_FULL.captures(full["description"].as_str()?)?;
    (auth[1] == full[1] && auth[2] == full[2] && full[3] == *tree)
        .then(|| format!("{} attempt {}", &auth[1], &auth[2]))
}

/// The newest merge-group run of this workflow for the commit, when it completed successfully.
/// The queue moves main to the commit it tested, so the head SHA identifies it.
pub(super) fn merge_group(runs: &Value, head: &str, repository: u64) -> Option<String> {
    if repository == 0 || head.is_empty() {
        return None;
    }
    let newest = runs["workflow_runs"]
        .as_array()?
        .iter()
        .filter(|run| {
            run["event"] == "merge_group"
                && run["head_sha"] == head
                && workflow_path(run) == WORKFLOW
                && run["repository"]["id"].as_u64() == Some(repository)
                && run["head_repository"]["id"].as_u64() == Some(repository)
        })
        .max_by_key(|run| run["id"].as_u64())?;
    if newest["status"] != "completed" || newest["conclusion"] != "success" {
        return None;
    }
    Some(format!(
        "merge-group run {} attempt {}",
        newest["id"].as_u64()?,
        newest["run_attempt"].as_u64()?
    ))
}

/// Confirm that a full receipt belongs to a successful, current attempt on this exact main SHA.
pub(super) fn main_has_full(statuses: &[Value], runs: &Value, head: &str, repository: u64) -> bool {
    if repository == 0 || !super::is_full_sha(head) {
        return false;
    }
    let Some(rows) = runs["workflow_runs"].as_array() else {
        return false;
    };
    let today = chrono::Utc::now().date_naive();
    let mut newest_full = None;
    let mut newest_unverified = None;
    for run in rows
        .iter()
        .filter(|run| run["head_sha"] == head && main_baseline(run, repository))
    {
        if run_has_full(statuses, run, head, repository) {
            if let Some(time) = started(run).filter(|time| time.date_naive() == today) {
                newest_full = std::cmp::max(newest_full, Some(time));
            }
        } else if crate::ci_watch::failed(run) || run["run_attempt"].as_u64().is_some_and(|n| n > 1)
        {
            // The latest attempt can hide an earlier failure. Without a receipt, ask for fresh coverage.
            let Some(time) = started(run) else {
                return false;
            };
            newest_unverified = std::cmp::max(newest_unverified, Some(time));
        }
    }
    newest_full > newest_unverified
}

/// Parse the start of the exact attempt in UTC for chronological comparison.
pub(crate) fn started(run: &Value) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(run["run_started_at"].as_str()?)
        .ok()
        .map(|time| time.with_timezone(&chrono::Utc))
}

/// Identify the dedicated full workflow, even if selection or receipt publication failed.
pub(crate) fn main_baseline(run: &Value, repository: u64) -> bool {
    run["head_branch"] == "main"
        && matches!(
            run["event"].as_str(),
            Some("schedule" | "workflow_dispatch")
        )
        && run["display_title"] == "Main full coverage"
        && same_workflow(run, repository)
}

/// Bind a run to the tests workflow and both repository IDs.
fn same_workflow(run: &Value, repository: u64) -> bool {
    repository > 0
        && workflow_path(run) == WORKFLOW
        && run["repository"]["id"].as_u64() == Some(repository)
        && run["head_repository"]["id"].as_u64() == Some(repository)
}

/// Confirm the receipt of one successful and current attempt on the supplied commit.
pub(crate) fn run_has_full(statuses: &[Value], run: &Value, head: &str, repository: u64) -> bool {
    if !super::is_full_sha(head)
        || run["head_sha"] != head
        || !main_baseline(run, repository)
        || run["status"] != "completed"
        || run["conclusion"] != "success"
    {
        return false;
    }
    let attempt = run["id"].as_u64().zip(run["run_attempt"].as_u64());
    statuses.iter().any(|status| {
        status["context"] == "ci-main-coverage"
            && status["state"] == "success"
            && status["creator"]["id"].as_u64() == Some(crate::land::main_gh::ci_publisher())
            && status["description"]
                .as_str()
                .and_then(super::coverage::full_attempt)
                .is_some_and(|proven| Some(proven) == attempt)
    })
}

/// Why main's caches do not cover the space-separated `keys`, or `None` when it holds each one.
/// `listing` is the pages of the cache listing, one JSON document after another; one that does not
/// parse leaves no key held.
pub(super) fn uncached(listing: &[u8], keys: &str) -> Option<String> {
    let pages: Vec<Value> = serde_json::Deserializer::from_slice(listing)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap_or_default();
    let held = |key: &str| {
        pages
            .iter()
            .filter_map(|page| page["actions_caches"].as_array())
            .flatten()
            .any(|cache| cache["ref"] == "refs/heads/main" && cache["key"] == key)
    };
    if keys.split_whitespace().next().is_none() {
        return Some("no cache key was given".into());
    }
    let missing: Vec<&str> = keys.split_whitespace().filter(|key| !held(key)).collect();
    (!missing.is_empty()).then(|| format!("main has no cache for {}", missing.join(" ")))
}

/// Reuse the latest earlier full gate receipt only if its attempt still has that conclusion.
pub(super) fn duplicate<'a>(
    statuses: &'a [Value],
    runs: &Value,
    head: &str,
    merge: &str,
    pr: u64,
    run: u64,
) -> Option<&'a str> {
    if pr == 0 || run == 0 {
        return None;
    }
    let (id, attempt, result) = statuses
        .iter()
        .filter(|status| {
            status["context"] == "train-ci" && status["creator"]["login"] == "github-actions[bot]"
        })
        .filter_map(|status| {
            let receipt = TRAIN_CI.captures(status["description"].as_str()?)?;
            let id = receipt[3].parse::<u64>().ok()?;
            let attempt = receipt[4].parse::<u64>().ok()?;
            (receipt[1] == *merge && receipt[2].parse() == Ok(pr) && id < run).then_some((
                id,
                attempt,
                &status["state"],
            ))
        })
        .max_by_key(|&(id, attempt, _)| (id, attempt))?;
    let result = result
        .as_str()
        .filter(|state| matches!(*state, "success" | "failure"))?;
    let mut matching = runs["workflow_runs"]
        .as_array()?
        .iter()
        .filter(|row| row["id"] == id);
    let previous = matching.next()?;
    (matching.next().is_none()
        && previous["head_sha"] == head
        && previous["event"] == "pull_request"
        && previous["run_attempt"] == attempt
        && previous["status"] == "completed"
        && previous["conclusion"] == result)
        .then_some(result)
}

/// Format the evidence posted for a full run whose tested tree equals its head tree.
pub(super) fn describe(run: &str, attempt: &str, tested: &str, head: &str) -> Option<String> {
    (!tested.is_empty() && tested == head)
        .then(|| format!("run {run} attempt {attempt} tree {tested}"))
}
/// Print evidence for a matching tree when suites ran in this workflow.
pub(super) fn ci_full(argv: &[String]) -> Result<(), String> {
    let args = super::args::Args::parse(
        argv,
        &[],
        &["run-id", "attempt", "tested-tree", "head-tree"],
    )?;
    if std::env::var("CI_REUSED_FULL").as_deref() == Ok("true") {
        return Err("this run reused a dispatch; no evidence posted".into());
    }
    let text = describe(
        args.required("run-id")?,
        args.required("attempt")?,
        args.required("tested-tree")?,
        args.required("head-tree")?,
    )
    .ok_or("the tested tree is not the head tree; no evidence posted")?;
    println!("{text}");
    Ok(())
}
