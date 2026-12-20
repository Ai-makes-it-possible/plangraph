//! Git and pull-request evidence for hand-launched writer clones.
use super::{has_checkout_target, keep, unavailable, Cleanup, Mode, PullReader};
use crate::{
    disk_hygiene::Report,
    main_target::{git_file, git_status, git_until},
    merged_sweep, reap_journal,
};
use std::{
    fs,
    io::{self, BufRead, BufReader, Seek, Write},
    path::Path,
    time::Instant,
};

/// Check out-of-band writer clones without making eligibility depend on a run record.
pub(super) fn reap_clone(
    cleanup: &Cleanup<'_>,
    root: &Path,
    clone: &Path,
    mode: Mode,
    pulls: &PullReader<'_>,
    report: &mut Report,
) -> io::Result<()> {
    if mode == Mode::TargetsOnly
        && (!clone.symlink_metadata()?.is_dir() || !has_checkout_target(clone))
    {
        return Ok(());
    }
    let meta = cleanup.directory(root, clone)?;
    if !clone.join(".git").symlink_metadata()?.is_dir() {
        return Err(io::Error::other("not a standalone clone"));
    }
    let branch = checked_branch(clone, cleanup.end)?;
    if matches!(branch.as_str(), "main" | "master") {
        return Err(io::Error::other("default branch"));
    }
    let finished = || -> io::Result<()> {
        let rows =
            pulls(clone, &branch).map_err(|error| unavailable("PR lookup unavailable", error))?;
        if rows.iter().any(|row| row.state == "OPEN") {
            return Err(io::Error::other("open PR"));
        }
        if rows
            .iter()
            .any(|row| matches!(row.state.as_str(), "MERGED" | "CLOSED"))
        {
            return Ok(());
        }
        Err(io::Error::other("no merged or closed PR"))
    };
    finished()?;
    let original_head = git_until(clone, &["rev-parse", "HEAD"], cleanup.end)?;
    let unchanged = || {
        if checked_branch(clone, cleanup.end)? != branch
            || git_until(clone, &["rev-parse", "HEAD"], cleanup.end)? != original_head
        {
            return Err(io::Error::other("branch or HEAD changed"));
        }
        Ok(())
    };
    cleanup.checkout_targets(clone, clone, unchanged, report);
    if mode == Mode::TargetsOnly {
        return Ok(());
    }

    cleanup.check_use(clone)?;
    if !crate::sweep_facts::clean_status(clone)? {
        return Err(io::Error::other("dirty checkout"));
    }
    if merged_sweep::inventory(clone)?.len() != 1
        || decode_line(git_until(
            clone,
            &["rev-parse", "--absolute-git-dir"],
            cleanup.end,
        )?)? != clone.join(".git").as_os_str().to_string_lossy()
    {
        return Err(io::Error::other("clone owns or uses another checkout"));
    }
    let bytes = cleanup.measure(clone, Some(&clone.join(".git")))?;
    unchanged()?;
    finished()?;
    published(clone, cleanup.end)?;
    // Repository and mount checks run again at the shared unlink boundary.
    cleanup.remove(
        root,
        clone,
        clone,
        &meta,
        bytes,
        "finished-hand-writer-clone",
        || {
            if !crate::sweep_facts::clean_status(clone)?
                || merged_sweep::inventory(clone)?.len() != 1
                || !reap_journal::directory(&clone.join(".git")).is_ok_and(|meta| meta.is_dir())
            {
                return Err(io::Error::other("dirty or changed checkout"));
            }
            Ok(())
        },
        unchanged,
        report,
    )?;
    Ok(())
}

/// Distinguish detached HEAD from an unavailable Git probe.
fn checked_branch(clone: &Path, deadline: Instant) -> io::Result<String> {
    let output = git_status(
        clone,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        deadline,
        None,
    )?;
    match output.status.code() {
        Some(0) => decode_line(output.stdout),
        Some(1) => Err(io::Error::other("no checked-out branch")),
        _ => Err(io::Error::other(format!(
            "git symbolic-ref: {}",
            output.status
        ))),
    }
}

/// Decode a Git path or branch without trimming significant spaces.
fn decode_line(bytes: Vec<u8>) -> io::Result<String> {
    let line = String::from_utf8(bytes).map_err(io::Error::other)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}

/// Exclude only commits advertised by origin now, so stale tracking refs cannot authorize deletion.
fn published(clone: &Path, end: Instant) -> io::Result<()> {
    let mut tips = tempfile::tempfile()?;
    let mut count = 0;
    git_file(clone, &["ls-remote", "origin"], end, |advertised| {
        count = advertised_tips(BufReader::new(advertised), &mut tips, end)?;
        Ok(())
    })
    .map_err(|error| unavailable("remote publication unavailable", error))?;
    tips.rewind()?;
    let args = [
        "--no-replace-objects",
        "rev-list",
        "--ignore-missing",
        "--max-count=1",
        "HEAD",
        "--branches",
        "--tags",
        "--glob=refs/stash",
        "--stdin",
    ];
    if count == 0 {
        return Err(io::Error::other("unpushed commits"));
    }
    let proof = git_status(clone, &args, end, Some(tips))?;
    if !proof.status.success() {
        return Err(io::Error::other(format!("git rev-list: {}", proof.status)));
    }
    if !proof.stdout.is_empty() {
        return Err(io::Error::other("unpushed commits"));
    }
    Ok(())
}

/// Stream validated negative tips to Git's stdin without a stdout or argument-size ceiling.
fn advertised_tips(
    advertised: impl BufRead,
    tips: &mut impl Write,
    end: Instant,
) -> io::Result<usize> {
    let mut count = 0;
    for row in advertised.lines() {
        if Instant::now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let row = row?;
        let (sha, reference) = row
            .split_once('\t')
            .ok_or_else(|| io::Error::other("invalid remote ref"))?;
        if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::other("invalid remote object id"));
        }
        if reference.is_empty() {
            return Err(io::Error::other("invalid remote ref"));
        }
        writeln!(tips, "^{sha}")?;
        count += 1;
    }
    Ok(count)
}

/// Inspect each immediate child without traversing a symlinked root.
pub(super) fn inspect_root(
    cleanup: &Cleanup<'_>,
    root: &Path,
    mode: Mode,
    pulls: &PullReader<'_>,
    report: &mut Report,
) -> io::Result<()> {
    let root = cleanup.root(root)?;
    let mut clones = fs::read_dir(&root)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    clones.sort_unstable();
    for clone in clones {
        if let Err(error) = reap_clone(cleanup, &root, &clone, mode, pulls, report) {
            keep(report, &clone, error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Stream advertisements larger than the normal Git capture limit, refusing invalid IDs.
    #[test]
    fn hand_writer_remote_advertisements_validate_each_id() {
        let end = Instant::now() + Duration::from_secs(10);
        let mut tips = Vec::new();
        let row = format!("{}\trefs/pull/1/head\n", "a".repeat(40));
        let advertised = row.repeat(25_000);
        assert!(advertised.len() > 1 << 20);
        assert_eq!(
            advertised_tips(advertised.as_bytes(), &mut tips, end).unwrap(),
            25_000
        );
        assert_eq!(advertised_tips(b"".as_slice(), &mut tips, end).unwrap(), 0);
        let error =
            advertised_tips(b"invalid\trefs/heads/main\n".as_slice(), &mut tips, end).unwrap_err();
        assert_eq!(error.to_string(), "invalid remote object id");
    }

    /// Only a detached HEAD maps to the no-branch diagnostic.
    #[test]
    fn hand_writer_branch_probe_preserves_tool_errors() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        let timeout = checked_branch(path, Instant::now()).unwrap_err();
        assert_eq!(timeout.kind(), io::ErrorKind::TimedOut);
        let error = checked_branch(path, Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert!(
            error.to_string().starts_with("git symbolic-ref:"),
            "{error}"
        );
    }
}
