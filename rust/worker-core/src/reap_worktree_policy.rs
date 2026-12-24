//! Which registered worktrees the approved reaper may retire, and why.
use super::{merged_sweep::Options, sweep_facts, Evidence};
use crate::{
    disk_hygiene::git,
    lane_delete::run_git,
    reap_journal::{self, RETENTION},
    sweep_facts::{Protection, Pull},
};
use pg_reap::{Classification, Worktree, ABANDONED_RULE};
use std::{collections::BTreeSet, io, path::Path, time::SystemTime};

/// Judge one worktree on fresh evidence. `reason` is what its report or approval row says; work
/// that is not merged goes only under the abandoned reason, so a person approved it as such.
pub(super) fn judge(
    authority: &mut dyn FnMut(&Options<'_>, &str) -> io::Result<Evidence>,
    options: &Options<'_>,
    tree: &Worktree,
    inventory: &[Worktree],
    original: &Path,
    reason: &str,
    unfetched: &mut BTreeSet<String>,
) -> io::Result<()> {
    let branch = tree.branch.as_deref().unwrap_or(&tree.head);
    let (protection, pulls) = authority(options, branch)?;
    if check(options, tree, inventory, original, &protection, &pulls)? != ABANDONED_RULE {
        return Ok(());
    }
    if reason != ABANDONED_RULE {
        return Err(io::Error::other("unmerged-commits"));
    }
    // Asking for the head, not for a branch, reads every open pull request.
    let (_, open) = authority(options, &tree.head)?;
    refuse_open_pull_on_top(options.repo, &tree.head, &open, unfetched)
}

/// Return the rule that releases the worktree, or the protection that keeps it.
fn check(
    options: &Options<'_>,
    tree: &Worktree,
    inventory: &[Worktree],
    original: &Path,
    protection: &Protection,
    pulls: &[Pull],
) -> io::Result<&'static str> {
    let path = Path::new(&tree.path);
    reap_journal::directory(path)?;
    reap_journal::check_mounts(path)?;
    let now = SystemTime::now();
    let mut facts = sweep_facts::facts(options.repo, tree, protection, pulls, now)?;
    if !facts.clean {
        return Err(io::Error::other("dirty"));
    }
    if Path::new(&tree.path) != original {
        let overlaps = |p: &Path| p.starts_with(original) || original.starts_with(p);
        if !matches!(original.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
            || protection.guards.protects(original)
            || protection.claims.paths.iter().any(|p| overlaps(p))
            || protection.units.iter().any(|p| overlaps(p))
            || protection.unit_refs.iter().any(|r| overlaps(&r.path))
            || protection.cwds.iter().any(|p| p.starts_with(original))
        {
            return Err(io::Error::other("original path is in use"));
        }
    }
    // Age alone does not say that work was given up: its pull request was closed at this head,
    // or every run that used the checkout ended without success.
    facts.failed = !facts.merged_into_main
        && (tree.branch.is_some()
            && pulls
                .iter()
                .any(|pull| pull.state == "CLOSED" && pull.sha == tree.head)
            || crate::sweep_runs::gave_up(options.state, original)?);
    match pg_reap::classify_reap_worktree(
        tree,
        &facts,
        inventory,
        original != Path::new(&tree.path) || old_enough(tree, now)?,
    ) {
        // Ownership no longer counts an ancestor run, but moving a checkout under one would
        // leave a quarantine the broad deletion guard refuses until that run ends.
        Classification::Eligible { .. }
            if protection.guards.protects(original)
                || original
                    .canonicalize()
                    .is_ok_and(|path| protection.guards.protects(&path)) =>
        {
            Err(io::Error::other("original path is in use"))
        }
        Classification::Eligible { rule } => Ok(rule),
        Classification::Protected { reason } => Err(io::Error::other(reason)),
    }
}

/// An open pull request whose head builds on this head keeps the checkout, under any branch name
/// and from any fork. A head that cannot be read keeps it too.
fn refuse_open_pull_on_top(
    repo: &Path,
    head: &str,
    open: &[Pull],
    unfetched: &mut BTreeSet<String>,
) -> io::Result<()> {
    for pull in open.iter().filter(|pull| pull.state == "OPEN") {
        if builds_on(repo, &pull.sha, head, unfetched)? {
            return Err(io::Error::other("open-pr"));
        }
    }
    Ok(())
}

/// Whether the commit `tip` contains `head`. A fork's head is on no origin branch, so a commit
/// that is missing here is asked for by its id, once in a run: `unfetched` holds the ids that did
/// not come, so one unavailable head cannot use up the time of the unit for every checkout.
fn builds_on(
    repo: &Path,
    tip: &str,
    head: &str,
    unfetched: &mut BTreeSet<String>,
) -> io::Result<bool> {
    let ancestor = || {
        run_git(repo, &["merge-base", "--is-ancestor", head, tip], 30)
            .map(|output| output.status.code())
    };
    let mut code = ancestor()?;
    if !matches!(code, Some(0 | 1)) && unfetched.insert(tip.to_owned()) {
        // A fetch that fails or times out leaves the commit missing, which keeps the checkout.
        let _ = run_git(repo, &["fetch", "--no-tags", "--quiet", "origin", tip], 120);
        code = ancestor()?;
    }
    match code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(io::Error::other("open-pr-unreadable")),
    }
}

pub(super) fn old_enough(tree: &Worktree, now: SystemTime) -> io::Result<bool> {
    Ok(sweep_facts::idle_minutes(tree, now)? > RETENTION.as_secs() / 60)
}

/// The abandoned reason when the head is not on main, else none: the row keeps its merged reason.
pub(super) fn unmerged_reason(repo: &Path, head: &str) -> io::Result<Option<&'static str>> {
    let ahead = git(
        repo,
        &[
            "rev-list",
            "--count",
            head,
            "--not",
            "refs/remotes/origin/main",
        ],
    )?;
    Ok((ahead.trim() != "0").then_some(ABANDONED_RULE))
}

/// The local ref that keeps an abandoned head reachable after its checkout is gone.
fn archive_ref(head: &str) -> String {
    format!("refs/archive/wt/{head}")
}

/// Whether the archive holds this head (`true`) or does not exist yet (`false`). An indirect ref,
/// another target and a ref that cannot be read are refusals.
pub(super) fn archived(repo: &Path, head: &str) -> io::Result<bool> {
    let name = archive_ref(head);
    // One read gives the target and whether the ref is indirect, so a swap cannot fall between.
    let row = git(
        repo,
        &["for-each-ref", "--format=%(objectname) %(symref)", &name],
    )?;
    match row.trim_end() {
        // A symbolic ref with no target is listed by no reader, so it must not look missing.
        "" if run_git(repo, &["symbolic-ref", "-q", &name], 30)?
            .status
            .code()
            == Some(1) =>
        {
            Ok(false)
        }
        "" => Err(io::Error::other("archive-invalid")),
        found if found == head => Ok(true),
        found if found.contains(' ') && !found.contains('\n') => {
            Err(io::Error::other("archive-invalid"))
        }
        _ => Err(io::Error::other("archive-conflict")),
    }
}

/// Require the archive to be a direct ref at exactly this commit.
pub(super) fn verify_archive(repo: &Path, head: &str) -> io::Result<()> {
    if archived(repo, head)? {
        Ok(())
    } else {
        Err(io::Error::other("archive-missing"))
    }
}

/// Create the archive ref, or accept the one that already holds this head.
pub(super) fn archive(repo: &Path, head: &str) -> io::Result<()> {
    if !archived(repo, head)? {
        // The zero old value makes this create-only: an existing ref is never moved.
        let zero = "0".repeat(head.len());
        git(
            repo,
            &["update-ref", "--no-deref", &archive_ref(head), head, &zero],
        )?;
    }
    verify_archive(repo, head)
}
