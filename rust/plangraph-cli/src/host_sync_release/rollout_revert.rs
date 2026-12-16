//! Open one revert pull request for a failed release under the fleet rollout lock.
use crate::{
    atomic,
    ci_watch::github::{Gh, Github},
};
use pg_worker_core::host_command;
use serde_json::Value;
use std::{
    fs, io,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const PENDING: &str = "requested; response pending";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Reconcile any pending request before submitting a revert under the fleet lock.
pub(super) fn request_once(gh: &mut Gh, sha: &str, requested: &Path) -> Result<(), String> {
    let pending = match fs::read_to_string(requested) {
        Ok(marker) if marker == PENDING => true,
        Ok(marker)
            if marker
                .trim_end()
                .strip_prefix("pull request #")
                .and_then(|number| number.parse::<u64>().ok())
                .is_some_and(|number| number > 0) =>
        {
            return Ok(())
        }
        Ok(_) => return Err("unrecognized revert request marker".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.to_string()),
    };
    let associated = gh.pages(&format!("commits/{sha}/pulls?per_page=100"), None)?;
    let mut merged = Vec::new();
    for candidate in associated {
        let Some(number) = candidate["number"].as_u64() else {
            continue;
        };
        let pr = gh.value(&format!("pulls/{number}"))?;
        if pr["merge_commit_sha"] == sha
            && pr["merged"] == true
            && pr["base"]["ref"] == "main"
            && pr["base"]["repo"]["full_name"] == gh.repo
        {
            merged.push(pr);
        }
    }
    let mut matching = merged.iter();
    let pr = matching
        .next()
        .ok_or("no merged pull request owns the failed main revision")?;
    if matching.next().is_some() {
        return Err("more than one merged pull request owns the failed main revision".into());
    }
    let node = pr["node_id"]
        .as_str()
        .ok_or("merged pull request has no node ID")?;
    let body =
        format!("Automatic host rollout failed for {sha}. A host restored the previous release.");
    if pending {
        // Sample the age before reading GitHub so an early absence cannot authorize a retry.
        let age = fs::metadata(requested)
            .and_then(|info| info.modified())
            .map_err(|error| error.to_string())?
            .elapsed()
            .map_err(|error| error.to_string())?;
        if let Some(number) = find_revert(gh, &body, &pr["merged_at"])? {
            return record_pull(requested, number);
        }
        if age < REQUEST_TIMEOUT {
            return Err("revert request is still within its submission window".into());
        }
    }
    atomic::write(requested, PENDING.as_bytes()).map_err(|e| e.to_string())?;
    let mut command = Command::new("gh");
    command.args([
            "api", "graphql",
            "-f", "query=mutation($id: ID!, $body: String!) { revertPullRequest(input: { pullRequestId: $id, body: $body }) { revertPullRequest { number } } }",
            "-f", &format!("id={node}"), "-f", &format!("body={body}"),
    ]);
    host_command::isolate_git(&mut command);
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut started = false;
    let output = match host_command::capture_until(
        &mut command,
        Some((deadline, deadline)),
        &mut started,
        false,
        Ok,
    ) {
        Ok(output) => output,
        Err(_) if !started && !pending => {
            fs::remove_file(requested)
                .map_err(|error| format!("clear unsubmitted revert: {error}"))?;
            return Err("could not start the revert request; retry on the next cycle".into());
        }
        Err(_) => return Err("cannot confirm the submitted revert request".into()),
    };
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "revert request returned an unreadable response")?;
    let number = value["data"]["revertPullRequest"]["revertPullRequest"]["number"]
        .as_u64()
        .filter(|&number| number > 0 && output.status.success())
        .ok_or("GitHub did not confirm the revert pull request")?;
    record_pull(requested, number)
}

/// Look through main's open and closed PRs as far back as the original merge.
fn find_revert(gh: &mut Gh, body: &str, merged_at: &Value) -> Result<Option<u64>, String> {
    let timestamp = |value: &Value| {
        value
            .as_str()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
    };
    let merged_at = timestamp(merged_at).ok_or("cannot date the original merge")?;
    const PAGE_SIZE: usize = 100;
    for page in 1..=10 {
        let endpoint = format!("pulls?state=all&base=main&sort=created&direction=desc&per_page={PAGE_SIZE}&page={page}");
        let result = gh.value(&endpoint)?;
        let pulls = result
            .as_array()
            .ok_or("invalid pull request list for revert reconciliation")?;
        if let Some(pull) = pulls.iter().find(|pull| {
            pull["body"]
                .as_str()
                .is_some_and(|text| text.trim_end() == body)
        }) {
            return pull["number"]
                .as_u64()
                .filter(|&number| number > 0)
                .map(Some)
                .ok_or_else(|| "matching revert has no pull request number".into());
        }
        if pulls.len() < PAGE_SIZE {
            return Ok(None);
        }
        let last_created = timestamp(&pulls.last().unwrap()["created_at"])
            .ok_or("cannot date the oldest pull request on the reconciliation page")?;
        if last_created < merged_at {
            return Ok(None);
        }
    }
    Err("revert reconciliation did not reach the original merge".into())
}

/// Persist the confirmed PR number under the fleet lock.
fn record_pull(requested: &Path, number: u64) -> Result<(), String> {
    atomic::write(requested, format!("pull request #{number}\n").as_bytes())
        .map_err(|e| e.to_string())
}
