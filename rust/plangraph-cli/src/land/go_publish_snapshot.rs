//! Read an exact snapshot of the protected decision log.
use super::{chain, finish_row::DECISIONS_LOG, git};
use crate::decision_ledger::transfer::{capture_origin, data_origin_bytes};
use std::{path::Path, time::Duration};

pub(super) const DATA_GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Read the live protected branch without treating a local tracking ref as authority.
pub(super) fn decision_tip(repo: &Path) -> Result<String, String> {
    observed_tip(&|args| data_origin_bytes(repo, args, DATA_GIT_TIMEOUT))
}

/// Parse the live protected branch returned by the caller's prepared Git transport.
fn observed_tip(read: &impl Fn(&[&str]) -> Result<Vec<u8>, String>) -> Result<String, String> {
    let refname = "refs/heads/main";
    let listing = read(&["ls-remote", "--exit-code", "origin", refname])?;
    let listing =
        std::str::from_utf8(&listing).map_err(|_| "data origin returned an unreadable answer")?;
    listing
        .trim()
        .split_once('\t')
        .filter(|(sha, name)| chain::full_sha(sha) && *name == refname)
        .map(|(sha, _)| sha.to_owned())
        .ok_or("data origin main has no exact decision tip".into())
}

/// Fetch decisions main and return its content only while it names the fetched commit.
pub(crate) fn decision_snapshot(repo: &Path) -> Result<(String, String), String> {
    decision_snapshot_at(repo, DECISIONS_LOG, false, |args| {
        data_origin_bytes(repo, args, DATA_GIT_TIMEOUT)
    })
}

/// Read an isolated object at the verified tip. Waivers can follow a protected rewrite.
pub(crate) fn decision_snapshot_at(
    repo: &Path,
    log: &str,
    follow_rewrite: bool,
    read: impl Fn(&[&str]) -> Result<Vec<u8>, String>,
) -> Result<(String, String), String> {
    let tracking = "refs/remotes/origin/main";
    let prior = if follow_rewrite {
        String::new()
    } else {
        git::out(repo, &["for-each-ref", "--format=%(objectname)", tracking])?
    };
    let refspec = if follow_rewrite {
        "+refs/heads/main:refs/remotes/origin/main"
    } else {
        "refs/heads/main:refs/remotes/origin/main"
    };
    read(&[
        "fetch",
        "--quiet",
        "--show-forced-updates",
        "origin",
        refspec,
    ])?;
    let tip = git::out(repo, &["rev-parse", tracking])?;
    if !prior.is_empty() && git::out(repo, &["merge-base", "--is-ancestor", &prior, &tip]).is_err()
    {
        return Err("data origin main is not a fast-forward of the tracked decision tip".into());
    }
    if observed_tip(&read)? != tip {
        return Err("data origin main moved during decision read".into());
    }
    let bytes = capture_origin(
        &mut git::command(repo, None),
        &["cat-file", "blob", &format!("{tip}:{log}")],
        DATA_GIT_TIMEOUT,
    )
    .map_err(|reason| format!("cannot read protected decision log: {reason}"))?;
    let text =
        String::from_utf8(bytes).map_err(|error| format!("unreadable decision log: {error}"))?;
    crate::decision_ledger::DecisionLog::parse(&text)?;
    Ok((tip, text))
}
