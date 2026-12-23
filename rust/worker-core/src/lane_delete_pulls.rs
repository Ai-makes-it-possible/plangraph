//! The open pull requests a delete or a sweep must respect, read whole or not at all.
use crate::host_command;
use std::{io, path::Path, process::Command, time::Duration};

/// One open pull request as the sweeps read it.
#[derive(serde::Deserialize)]
pub struct OpenPull {
    #[serde(rename = "headRefName")]
    pub head: String,
    #[serde(rename = "baseRefName")]
    pub base: String,
    #[serde(rename = "headRefOid")]
    pub sha: String,
}

/// The message of a read that did not return the whole list: callers stop their run on it.
pub const OPEN_READ_INCOMPLETE: &str = "open pull requests could not be read whole";

/// Open pull requests of `gh_target` (`[HOST/]OWNER/NAME`, the checkout's repository when `None`),
/// optionally only those with `--head`/`--base` equal to a name. `gh` reads them page by page to
/// the end; a failed or unreadable answer is an error and never authorizes a delete.
pub fn open_pulls(
    repo: &Path,
    gh_target: Option<&str>,
    filter: Option<(&str, &str)>,
) -> io::Result<Vec<OpenPull>> {
    // `gh` needs a number; this one is no ceiling a repository reaches.
    let every = i32::MAX.to_string();
    let mut command = Command::new("gh");
    command
        .current_dir(repo)
        .args(["pr", "list", "--state", "open", "--limit", &every]);
    if let Some(target) = gh_target {
        command.args(["--repo", target]);
    }
    if let Some((flag, name)) = filter {
        command.args([flag, name]);
    }
    command.args(["--json", "number,headRefName,baseRefName,headRefOid"]);
    let incomplete = |why: String| io::Error::other(format!("{OPEN_READ_INCOMPLETE}: {why}"));
    let out = host_command::capture_with_stdout_limit(
        &mut command,
        Duration::from_secs(600),
        64 * 1024 * 1024,
    )
    .map_err(|e| incomplete(e.to_string()))?;
    if !out.status.success() {
        return Err(incomplete("gh failed".into()));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| incomplete(e.to_string()))
}

/// The open pull request that uses `reference` as head or as base, if any (fresh, per ref).
pub fn open_pr_use(
    repo: &Path,
    gh_target: Option<&str>,
    reference: &str,
) -> io::Result<Option<&'static str>> {
    let short = reference.strip_prefix("refs/heads/").unwrap_or(reference);
    for (flag, why) in [("--head", "open-pr-head"), ("--base", "open-pr-base")] {
        if !open_pulls(repo, gh_target, Some((flag, short)))?.is_empty() {
            return Ok(Some(why));
        }
    }
    Ok(None)
}
