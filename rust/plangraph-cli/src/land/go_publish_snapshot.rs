//! Read an exact snapshot of the protected decision log for computed GO publication.
use super::{chain, data_origin, git, Path, DATA_GIT_TIMEOUT, DECISIONS_LOG};

/// Read the live protected branch without treating a local tracking ref as authority.
pub(super) fn decision_tip(repo: &Path) -> Result<String, String> {
    let refname = "refs/heads/main";
    let listing = data_origin(
        repo,
        &["ls-remote", "--exit-code", "origin", refname],
        DATA_GIT_TIMEOUT,
    )?;
    listing
        .split_once('\t')
        .filter(|(sha, name)| chain::full_sha(sha) && *name == refname)
        .map(|(sha, _)| sha.to_owned())
        .ok_or("go-publish: decisions main has no exact tip".into())
}

/// Fetch decisions main and return its content only while it names the fetched commit.
pub(super) fn decision_snapshot(repo: &Path) -> Result<(String, String), String> {
    data_origin(
        repo,
        &[
            "fetch",
            "--quiet",
            "origin",
            "refs/heads/main:refs/remotes/origin/main",
        ],
        DATA_GIT_TIMEOUT,
    )?;
    let tip = git::out(repo, &["rev-parse", "refs/remotes/origin/main"])?;
    if decision_tip(repo)? != tip {
        return Err("go-publish: decisions main moved during read".into());
    }
    let bytes = git::bytes(repo, &["show", &format!("{tip}:{DECISIONS_LOG}")])?;
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    Ok((tip, text))
}
