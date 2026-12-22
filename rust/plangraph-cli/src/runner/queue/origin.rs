//! Bind the complete queue candidate to authenticated PR heads before private placement.
use super::{var, Github, Value};
use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;

const LIMIT: usize = 16;

/// Read the first-parent queue chain from the real candidate and bind it to the Actions event.
pub(super) fn candidate(
    api: &mut impl Github,
    repo: u64,
    event: &Value,
) -> Result<(), &'static str> {
    let group = &event["merge_group"];
    let (Some(base), Some(head), Some(branch)) = (
        group["base_sha"].as_str().filter(|sha| valid_sha(sha)),
        group["head_sha"].as_str().filter(|sha| valid_sha(sha)),
        group["head_ref"].as_str(),
    ) else {
        return Err("missing_merge_group_coordinates");
    };
    if event["repository"]["id"] != repo
        || event["action"] != "checks_requested"
        || group["base_ref"] != "refs/heads/main"
        || head != var("GITHUB_SHA")
        || branch != var("GITHUB_REF")
    {
        return Err("unverified_merge_group_coordinates");
    }
    let out = pg_worker_core::host_command::capture_with_stdout_limit(
        &mut history_command(base, head),
        Duration::from_secs(5),
        4096,
    )
    .map_err(|_| "queue_history_unavailable")?;
    if !out.status.success() {
        return Err("queue_history_unavailable");
    }
    let history = std::str::from_utf8(&out.stdout).map_err(|_| "invalid_queue_history")?;
    let run_id = var("GITHUB_RUN_ID").parse::<u64>().ok();
    verify(api, repo, branch, base, head, history, run_id).map_err(|_| "unverified_queue_origin")
}

/// Protect the Git invocation even when the host command removes inherited GIT_* variables.
pub(super) fn history_command(base: &str, head: &str) -> Command {
    let mut command = Command::new("git");
    command.args([
        "--no-replace-objects",
        "rev-list",
        "--first-parent",
        "--parents",
        &format!("--max-count={}", LIMIT + 1),
        &format!("{base}..{head}"),
        "--",
    ]);
    command
}

/// Verify every candidate contribution and the authenticated run inventory for stacked groups.
pub(super) fn verify(
    api: &mut impl Github,
    repo: u64,
    branch: &str,
    base: &str,
    head: &str,
    history: &str,
    run_id: Option<u64>,
) -> Result<(), String> {
    let pr = branch
        .strip_prefix("refs/heads/gh-readonly-queue/main/pr-")
        .and_then(|refname| refname.split_once('-'))
        .and_then(|(pr, _)| pr.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or("missing queue PR number")?;
    let mut expected = head;
    let mut introduced = Vec::new();
    for row in history.lines() {
        let parents: Vec<_> = row.split_whitespace().collect();
        let [commit, first, second] = parents.as_slice() else {
            return Err("queue contribution lacks an exact PR parent".into());
        };
        if *commit != expected
            || !valid_sha(first)
            || !valid_sha(second)
            || introduced.contains(second)
        {
            return Err("ambiguous queue contribution".into());
        }
        introduced.push(*second);
        expected = first;
    }
    if introduced.is_empty() || introduced.len() > LIMIT || expected != base {
        return Err("queue history does not reach the exact event base".into());
    }
    let mut members = BTreeMap::from([(introduced[0], pr)]);
    if introduced.len() > 1 {
        let id = run_id
            .filter(|id| *id > 0)
            .ok_or("missing merge group run ID")?;
        let run = api.value(&format!("actions/runs/{id}"))?;
        if run["id"] != id
            || run["event"] != "merge_group"
            || run["repository"]["id"] != repo
            || run["head_repository"]["id"] != repo
            || run["head_sha"] != head
        {
            return Err("run does not match this merge group".into());
        }
        let prs = run["pull_requests"]
            .as_array()
            .ok_or("missing queue membership")?;
        if prs.len() != introduced.len() {
            return Err("incomplete queue membership".into());
        }
        members.clear();
        for p in prs {
            let bound = p["head"]["sha"].as_str().and_then(|sha| {
                introduced
                    .iter()
                    .copied()
                    .find(|introduced| *introduced == sha)
            });
            let number = p["number"].as_u64().filter(|n| *n > 0);
            match (bound, number) {
                (Some(sha), Some(n))
                    if !members.contains_key(sha) && !members.values().any(|v| *v == n) =>
                {
                    members.insert(sha, n);
                }
                _ => return Err("ambiguous queue membership".into()),
            }
        }
        if members.get(introduced[0]) != Some(&pr) {
            return Err("run membership disagrees with the queue ref".into());
        }
    }
    for (sha, number) in members {
        let pull = api.value(&format!("pulls/{number}"))?;
        if pull["number"] != number
            || pull["state"] != "open"
            || pull["head"]["sha"] != sha
            || pull["head"]["repo"]["id"] != repo
            || pull["base"]["repo"]["id"] != repo
            || pull["base"]["ref"] != "main"
        {
            return Err("queue PR identity does not prove same-repository origin".into());
        }
    }
    Ok(())
}

/// Check a full Git object name before it enters the Git range or API proof.
fn valid_sha(sha: &str) -> bool {
    sha.len() == 40
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
