//! In what order the queue fills and how fast: two entries while green heads wait, and a third
//! once a merge run has all its jobs placed and fewer than ten of them left.
use crate::ci_watch::github::Github;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

/// The code entries the queue takes without looking at a run.
pub(super) const ALWAYS: usize = 2;
const LEFT: usize = 10;
pub(super) const WORKFLOW: &str = ".github/workflows/tests.yml";
const SELECT: &str = "Select suites for this change";
/// The jobs of the test workflow that later jobs wait for: while one is unfinished, GitHub does
/// not list all jobs of the run yet.
pub(super) const FEEDS: [&str; 5] = [
    SELECT,
    "Fleet projection helper (one release build)",
    "Rust workspace on Linux: fmt, clippy, tests",
    "Compile PostgreSQL integration fixtures",
    "Build the web check executables",
];

/// Whether the merge run of one queued commit leaves room for another entry.
fn placed(gh: &mut dyn Github, commit: &str) -> Result<bool, String> {
    let Some(run) = merge_run(gh, commit)? else {
        return Ok(false);
    };
    if run["status"] == "completed" {
        return Ok(true);
    }
    let id = run["id"].as_u64().ok_or("a run without an id")?;
    let endpoint = format!("actions/runs/{id}/jobs?filter=latest&per_page=100");
    Ok(jobs_placed(&gh.pages(&endpoint, Some("jobs"))?))
}

/// The newest tests workflow run for this exact merge-group commit.
pub(super) fn merge_run(gh: &mut dyn Github, commit: &str) -> Result<Option<Value>, String> {
    let endpoint = format!("actions/runs?head_sha={commit}&event=merge_group&per_page=100");
    let runs = gh.pages(&endpoint, Some("workflow_runs"))?;
    let exact = |run: &Value| {
        run["path"] == WORKFLOW && run["event"] == "merge_group" && run["head_sha"] == commit
    };
    let mut seen = BTreeSet::new();
    runs.into_iter()
        .filter(exact)
        .try_fold(None, |winner: Option<Value>, run| {
            let id = run["id"]
                .as_u64()
                .filter(|id| *id > 0 && seen.insert(*id))
                .ok_or("invalid or repeated merge run id")?;
            Ok(
                if winner
                    .as_ref()
                    .is_some_and(|old| old["id"].as_u64() > Some(id))
                {
                    winner
                } else {
                    Some(run)
                },
            )
        })
}

/// Every unfinished job runs, none of them feeds another, and fewer than ten are left.
fn jobs_placed(jobs: &[Value]) -> bool {
    let unfinished: Vec<_> = jobs
        .iter()
        .filter(|job| job["status"] != "completed")
        .collect();
    jobs.iter()
        .any(|job| job["name"] == SELECT && job["status"] == "completed")
        && (1..LEFT).contains(&unfinished.len())
        && unfinished.iter().all(|job| {
            job["status"] == "in_progress" && !FEEDS.iter().any(|name| job["name"] == *name)
        })
}

/// Whether some queued code entry has a merge run that leaves room for a third.
pub(super) fn third_fits(
    gh: &mut dyn Github,
    queue: &BTreeMap<u64, Option<String>>,
    code: &BTreeSet<u64>,
) -> Result<bool, String> {
    for commit in code
        .iter()
        .filter_map(|number| queue.get(number)?.as_deref())
    {
        if placed(gh, commit)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The order file: a pull request number or a head branch at the start of each line, `#` for a
/// comment. It only sorts the candidates; a missing file sorts nothing.
pub(super) fn order(home: &Path) -> Result<Vec<String>, String> {
    match fs::read_to_string(home.join(".config/plangraph/land-queue.order")) {
        Ok(text) => Ok(text
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|word| !word.starts_with('#'))
            .map(str::to_owned)
            .collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("order file: {}", error.kind())),
    }
}

/// Where the order file puts one pull request: the listed ones first, in its order.
pub(super) fn place(order: &[String], number: u64, branch: &str) -> usize {
    order
        .iter()
        .position(|word| word == branch || word.parse() == Ok(number))
        .unwrap_or(usize::MAX)
}
