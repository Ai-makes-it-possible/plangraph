//! Read an exact snapshot of the protected decision log.
use super::{chain, finish_row::DECISIONS_LOG, git};
use crate::decision_ledger::transfer::{data_origin, data_origin_bytes};
use std::{path::Path, time::Duration};

pub(super) const DATA_GIT_TIMEOUT: Duration = Duration::from_secs(60);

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
        .ok_or("data origin main has no exact decision tip".into())
}

/// Fetch decisions main and return its content only while it names the fetched commit.
pub(crate) fn decision_snapshot(repo: &Path) -> Result<(String, String), String> {
    data_origin(
        repo,
        &[
            "fetch",
            "--quiet",
            "origin",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
        DATA_GIT_TIMEOUT,
    )?;
    let tip = git::out(repo, &["rev-parse", "refs/remotes/origin/main"])?;
    if decision_tip(repo)? != tip {
        return Err("data origin main moved during decision read".into());
    }
    let bytes = data_origin_bytes(
        repo,
        &["cat-file", "blob", &format!("{tip}:{DECISIONS_LOG}")],
        DATA_GIT_TIMEOUT,
    )
    .map_err(|reason| format!("cannot read protected decision log: {reason}"))?;
    let text =
        String::from_utf8(bytes).map_err(|error| format!("unreadable decision log: {error}"))?;
    Ok((tip, text))
}
