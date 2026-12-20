//! Git and pull-request evidence for hand-launched writer clones.
use super::{git, keep, Cleanup, Mode, PullReader};
use crate::{disk_hygiene::Report, merged_sweep, reap_journal};
use std::{fs, io, path::Path};

/// Check out-of-band writer clones without making eligibility depend on a run record.
pub(super) fn reap_clone(
    cleanup: &Cleanup<'_>,
    root: &Path,
    clone: &Path,
    mode: Mode,
    pulls: &PullReader<'_>,
    report: &mut Report,
) -> io::Result<()> {
    let meta = cleanup.directory(root, clone)?;
    if !clone.join(".git").symlink_metadata()?.is_dir() {
        return Err(io::Error::other("not a standalone clone"));
    }
    let branch = git(clone, &["symbolic-ref", "--short", "HEAD"], cleanup.end)
        .map_err(|_| io::Error::other("no checked-out branch"))?;
    if matches!(branch.as_str(), "main" | "master") {
        return Err(io::Error::other("default branch"));
    }
    let finished = || -> io::Result<()> {
        let rows = pulls(clone, &branch)
            .map_err(|error| io::Error::other(format!("PR lookup unavailable: {error}")))?;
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
    let original_head = git(clone, &["rev-parse", "HEAD"], cleanup.end)?;
    let unchanged = || {
        if git(clone, &["symbolic-ref", "--short", "HEAD"], cleanup.end)? != branch
            || git(clone, &["rev-parse", "HEAD"], cleanup.end)? != original_head
        {
            return Err(io::Error::other("branch or HEAD changed"));
        }
        Ok(())
    };
    cleanup.checkout_targets(
        clone,
        clone,
        || {
            unchanged()?;
            finished()
        },
        report,
    );
    if mode == Mode::TargetsOnly {
        return Ok(());
    }

    cleanup.check_use(clone)?;
    if !crate::sweep_facts::clean_status(clone)? {
        return Err(io::Error::other("dirty checkout"));
    }
    if merged_sweep::inventory(clone)?.len() != 1
        || git(clone, &["rev-parse", "--absolute-git-dir"], cleanup.end)?
            != clone.join(".git").as_os_str().to_string_lossy()
    {
        return Err(io::Error::other("clone owns or uses another checkout"));
    }
    let bytes = cleanup.measure(clone, Some(&clone.join(".git")))?;
    // Repository and mount checks run again at the shared unlink boundary.
    cleanup.remove(
        root,
        clone,
        clone,
        &meta,
        bytes,
        "finished-hand-writer-clone",
        || {
            finished()?;
            published(clone, cleanup.end)?;
            unchanged()?;
            if !crate::sweep_facts::clean_status(clone)?
                || merged_sweep::inventory(clone)?.len() != 1
                || !reap_journal::directory(&clone.join(".git")).is_ok_and(|meta| meta.is_dir())
            {
                return Err(io::Error::other("dirty or changed checkout"));
            }
            Ok(())
        },
        report,
    )?;
    Ok(())
}

/// Exclude only commits advertised by origin now, so stale tracking refs cannot authorize deletion.
fn published(clone: &Path, end: std::time::Instant) -> io::Result<()> {
    let advertised = git(clone, &["ls-remote", "origin"], end)
        .map_err(|_| io::Error::other("remote publication unavailable"))?;
    let mut args = vec![
        "--no-replace-objects",
        "rev-list",
        "--ignore-missing",
        "--max-count=1",
        "HEAD",
        "--branches",
        "--tags",
        "--glob=refs/stash",
        "--not",
    ];
    for row in advertised.lines() {
        let (sha, _) = row
            .split_once('\t')
            .ok_or_else(|| io::Error::other("invalid remote ref"))?;
        if sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::other("invalid remote object id"));
        }
        args.push(sha);
    }
    if args.len() == 9 || !git(clone, &args, end)?.is_empty() {
        return Err(io::Error::other("unpushed commits"));
    }
    Ok(())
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
