//! Isolate the only conflict the main catch-up can resolve automatically.
use super::git;
use std::path::Path;

/// Require one patch-equivalent main commit and no extra net change from merge wrappers.
pub(super) fn equivalent(repo: &Path, alpha: &str, main: &str) -> Result<bool, String> {
    let cherry = git::out(repo, &["cherry", alpha, main])?;
    let Some(commit) = cherry
        .strip_prefix("- ")
        .filter(|text| !text.contains('\n'))
    else {
        return Ok(false);
    };
    let fork = git::out(repo, &["merge-base", alpha, main])?;
    let parent = format!("{commit}^");
    let delta = |from, to| {
        git::bytes(
            repo,
            &[
                "diff",
                "--raw",
                "--no-renames",
                "--abbrev=40",
                "-z",
                from,
                to,
            ],
        )
    };
    Ok(delta(&parent, commit)? == delta(&fork, main)?)
}

/// Retain alpha's side of each conflict made redundant by the patch already in its history.
pub(super) fn retain_alpha(repo: &Path, conflicts: &[String]) -> Result<(), String> {
    for path in conflicts {
        let ours = format!(":2:{path}");
        if git::out(repo, &["rev-parse", "--verify", &ours]).is_ok() {
            git::out(repo, &["checkout", "--ours", "--", path])?;
            git::out(repo, &["add", "--", path])?;
        } else {
            git::out(repo, &["rm", "--", path])?;
        }
    }
    Ok(())
}
