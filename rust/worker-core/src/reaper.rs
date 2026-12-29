//! Approval-gated worktree reaping uses the live sweep's evidence and policy.
use crate::{
    disk_hygiene::git,
    merged_sweep::{self, Options},
    reap_journal::{self, private_directory, Approval, Receipt, Row},
    sweep_facts::{self, Protection, Pull},
};
use pg_reap::{Worktree, ABANDONED_RULE};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    time::{Duration, SystemTime},
};

#[path = "reap_worktree_policy.rs"]
mod policy;

/// The approved plan contains only the JSON rows printed for eligible entries.
pub fn run(options: &Options<'_>, approval: Option<(&str, &str)>) -> io::Result<String> {
    run_with_readers(
        options,
        approval,
        |options| {
            Protection::load_with_processes(
                options.pins,
                options.state,
                options.claims_reader,
                crate::disk_runtime::process_references,
            )
        },
        sweep_facts::pull_inventory,
    )
}

pub(crate) type Evidence = (Rc<Protection>, Rc<Vec<Pull>>);

#[cfg(feature = "test-support")]
pub fn reap_with_authority(
    options: &Options<'_>,
    approval: Option<(&str, &str)>,
    mut authority: impl FnMut(&Options<'_>, &str) -> io::Result<(Protection, Vec<Pull>)>,
) -> io::Result<String> {
    run_using(options, approval, |options, branch| {
        authority(options, branch).map(|(protection, pulls)| (Rc::new(protection), Rc::new(pulls)))
    })
}

#[cfg(feature = "test-support")]
pub fn reap_with_readers(
    options: &Options<'_>,
    approval: Option<(&str, &str)>,
    protection: impl FnMut(&Options<'_>) -> io::Result<Protection>,
    pulls: impl FnMut(&Path, Option<&str>) -> io::Result<Vec<Pull>>,
) -> io::Result<String> {
    run_with_readers(options, approval, protection, pulls)
}

fn run_with_readers(
    options: &Options<'_>,
    approval: Option<(&str, &str)>,
    mut protection: impl FnMut(&Options<'_>) -> io::Result<Protection>,
    mut pulls: impl FnMut(&Path, Option<&str>) -> io::Result<Vec<Pull>>,
) -> io::Result<String> {
    let mut snapshot = None;
    let mut pull_cache = BTreeMap::new();
    run_using(options, approval, |options, reference| {
        let branch = reference.strip_prefix("refs/heads/");
        if approval.is_some() {
            return Ok((
                Rc::new(protection(options)?),
                Rc::new(pulls(options.repo, branch)?),
            ));
        }
        let protection = cached(snapshot.get_or_insert_with(|| protection(options).map(Rc::new)))?;
        // All detached heads share one complete open-PR inventory.
        let pulls = cached(
            pull_cache
                .entry(branch.map(str::to_owned))
                .or_insert_with(|| pulls(options.repo, branch).map(Rc::new)),
        )?;
        Ok((protection, pulls))
    })
}

fn cached<T>(result: &io::Result<Rc<T>>) -> io::Result<Rc<T>> {
    result
        .as_ref()
        .map(Rc::clone)
        .map_err(|error| io::Error::new(error.kind(), error.to_string()))
}

fn within(path: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| path != root && path.starts_with(root))
}

fn roots(options: &Options<'_>) -> io::Result<Vec<PathBuf>> {
    let mut roots = Vec::new();
    for root in options
        .roots
        .iter()
        .cloned()
        .chain(["runs", "worktrees"].map(|name| options.state.join(name)))
    {
        match root.canonicalize() {
            Ok(root) if root.parent().is_some() => roots.push(root),
            Ok(_) => return Err(io::Error::other("refusing filesystem root")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(roots)
}

fn run_using(
    options: &Options<'_>,
    approval: Option<(&str, &str)>,
    mut authority: impl FnMut(&Options<'_>, &str) -> io::Result<Evidence>,
) -> io::Result<String> {
    let approval = approval
        .map(|(id, plan)| Approval::parse(id, plan))
        .transpose()?;
    let repo = options.repo.canonicalize()?;
    let state = options.state.canonicalize()?;
    let options = &Options {
        repo: &repo,
        state: &state,
        ..*options
    };
    let _sweep = if approval.is_some() {
        Some(
            crate::lockfile::try_lock(&state.join("merged-sweep.lock"))
                .map_err(io::Error::other)?
                .ok_or_else(|| io::Error::other("another sweep is running"))?,
        )
    } else {
        None
    };
    git(&repo, &["fetch", "--prune", "origin"])?;
    let roots = roots(options)?;
    let quarantine = state.join("reap-quarantine");
    if quarantine.symlink_metadata().is_ok() {
        private_directory(&quarantine)?;
    }
    let inventory = merged_sweep::inventory(&repo)?;
    // Heads of open pull requests that origin did not serve in this run.
    let mut unfetched = BTreeSet::new();
    let mut report = protected_storage(&roots, &inventory);
    for tree in &inventory {
        let path = Path::new(&tree.path);
        if tree.is_main || (!path.starts_with(&quarantine) && !within(path, &roots)) {
            continue;
        }
        let outcome = (|| -> io::Result<String> {
            crate::cleanup_policy::Policy::load()?.check(path, Some(&repo))?;
            let staged = receipt(path, &quarantine, &repo, tree, &roots)?;
            let original = staged
                .as_ref()
                .map_or(path, |(_, r)| r.row.original.as_path());
            crate::cleanup_policy::Policy::load()?.check(original, Some(&repo))?;
            crate::sweep_runs::check_original(options.state, original)?;
            reap_journal::directory(path)?;
            reap_journal::check_mounts(path)?;
            if !sweep_facts::clean_status(path)? {
                return Err(io::Error::other("dirty"));
            }
            if staged.is_none() && !policy::old_enough(tree, SystemTime::now())? {
                return Err(io::Error::other("idle-below-clean-threshold"));
            }
            let mut row = Row::new(&repo, path, original, tree)?;
            // A quarantined row keeps the reason it was approved under.
            match &staged {
                Some((_, receipt)) => row.reason.clone_from(&receipt.row.reason),
                None => {
                    if let Some(reason) = policy::unmerged_reason(&repo, &tree.head)? {
                        row.reason = reason.into();
                    }
                }
            }
            let abandoned = row.reason == ABANDONED_RULE;
            // A report offers no move that a bad archive ref would refuse.
            let kept = |head: &str| match &staged {
                Some(_) if abandoned => policy::verify_archive(&repo, head),
                None if abandoned => policy::archived(&repo, head).map(drop),
                _ => Ok(()),
            };
            if approval.is_none() {
                policy::judge(
                    &mut authority,
                    options,
                    tree,
                    &inventory,
                    original,
                    &row.reason,
                    &mut unfetched,
                )?;
                kept(&row.head)?;
                return Ok(serde_json::to_string(&row)?);
            }
            let approval = approval
                .as_ref()
                .filter(|plan| plan.rows.contains(&row))
                .ok_or_else(|| io::Error::other("outside approved plan"))?;
            policy::judge(
                &mut authority,
                options,
                tree,
                &inventory,
                original,
                &row.reason,
                &mut unfetched,
            )?;
            let _legacy = legacy_attempt_lock(original)?;
            let _creation = crate::worktree::mutation_lock(&repo).map_err(io::Error::other)?;
            let fresh = merged_sweep::inventory(&repo)?;
            let current = fresh
                .iter()
                .find(|w| w.path == tree.path && row.same_worktree(w))
                .ok_or_else(|| io::Error::other("worktree changed after approval"))?;
            crate::cleanup_policy::Policy::load()?.check(original, Some(&repo))?;
            crate::sweep_runs::check_original(options.state, original)?;
            policy::judge(
                &mut authority,
                options,
                current,
                &fresh,
                original,
                &row.reason,
                &mut unfetched,
            )?;
            if let Some((slot, receipt)) = staged.as_ref() {
                // Deleting is its own decision: the approval that moved the checkout is spent.
                if receipt.approval == approval.id {
                    return Err(io::Error::other("deletion-needs-a-new-approval"));
                }
                reap_journal::verify_restore_objects(&repo, &row.head, None)?;
                policy::judge(
                    &mut authority,
                    options,
                    current,
                    &fresh,
                    original,
                    &row.reason,
                    &mut unfetched,
                )?;
                kept(&row.head)?;
                merged_sweep::verify_checkout(current)?;
                reap_journal::delete(options.state, slot, approval.id, &row, || {
                    crate::cleanup_policy::remove(
                        path,
                        Some(&repo),
                        Some(&state),
                        "approved-worktree-reap",
                        || mutate_git(options.repo, &["worktree", "remove", "--", &current.path]),
                    )
                })
            } else {
                merged_sweep::verify_checkout(current)?;
                if abandoned {
                    policy::archive(&repo, &row.head)?;
                }
                reap_journal::stage(options.state, &quarantine, approval.id, &row, |dest| {
                    let dest = dest
                        .to_str()
                        .ok_or_else(|| io::Error::other("non-UTF-8 quarantine path"))?;
                    mutate_git(
                        options.repo,
                        &["worktree", "move", "--", &current.path, dest],
                    )
                })
            }
        })();
        match outcome {
            Ok(line) => writeln!(report, "{line}").unwrap(),
            Err(error) => {
                writeln!(report, "protected {}: {error}", tree.path.escape_debug()).unwrap()
            }
        }
    }
    crate::reap_run_dirs::report(
        options,
        &quarantine,
        approval.as_ref(),
        &mut authority,
        &mut report,
    )?;
    Ok(report)
}

fn mutate_git(repo: &Path, args: &[&str]) -> io::Result<()> {
    let result = crate::host_command::capture(
        Command::new("git").current_dir(repo).args(args),
        Duration::from_secs(30),
    )?;
    if !result.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&result.stderr).trim().to_string(),
        ));
    }
    Ok(())
}

fn legacy_attempt_lock(path: &Path) -> io::Result<Option<crate::lockfile::LockGuard>> {
    if !path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("attempt-"))
    {
        return Ok(None);
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("attempt root unavailable"))?;
    legacy_creation_lock(parent).map(Some)
}

/// Share the lock used by the legacy attempt creator while registering a checkout.
pub(crate) fn legacy_creation_lock(root: &Path) -> io::Result<crate::lockfile::LockGuard> {
    reap_journal::directory(root)?;
    let lock = root.join(".lock");
    if lock.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err(io::Error::other("unsafe attempt creation lock"));
    }
    crate::lockfile::try_lock(&lock)
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("attempt creation in progress"))
}

fn protected_storage(roots: &[PathBuf], inventory: &[Worktree]) -> String {
    let mut report = String::new();
    let mut targets = crate::cargo_cache::shared_cache_roots().unwrap_or_default();
    targets.extend(
        crate::cargo_build_target::inventory()
            .0
            .into_iter()
            .map(|row| row.primary),
    );
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        targets.push(target.into());
    }
    targets.sort();
    targets.dedup();
    for target in targets {
        if target.exists() {
            writeln!(
                report,
                "protected cargo-target {}: managed by disk hygiene",
                target.to_string_lossy().escape_debug()
            )
            .unwrap();
        }
    }
    let mut clones = std::collections::BTreeSet::new();
    clones.extend(
        inventory
            .iter()
            .filter(|tree| tree.is_main)
            .map(|tree| PathBuf::from(&tree.path)),
    );
    for root in roots {
        if let Ok(entries) = fs::read_dir(root) {
            clones.extend(
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.join(".git").symlink_metadata().is_ok_and(|m| m.is_dir())),
            );
        }
    }
    for path in clones {
        writeln!(
            report,
            "protected push-clone {}: repository clone",
            path.to_string_lossy().escape_debug()
        )
        .unwrap();
    }
    report
}

fn receipt(
    path: &Path,
    quarantine: &Path,
    repo: &Path,
    tree: &Worktree,
    roots: &[PathBuf],
) -> io::Result<Option<(PathBuf, Receipt)>> {
    if !path.starts_with(quarantine) {
        return Ok(None);
    }
    let slot = path
        .parent()
        .filter(|p| p.parent() == Some(quarantine))
        .filter(|_| path.file_name().is_some_and(|n| n == "worktree"))
        .ok_or_else(|| io::Error::other("unknown quarantine slot"))?;
    private_directory(slot)?;
    let receipt = Receipt::read(slot)?;
    if receipt.row.repo != repo
        || !within(&receipt.row.original, roots)
        || receipt.row.original.starts_with(quarantine)
        || !receipt.row.same_worktree(tree)
    {
        return Err(io::Error::other("quarantine receipt mismatch"));
    }
    if !receipt.ready(reap_journal::timestamp()?) {
        return Err(io::Error::other("quarantine-hold"));
    }
    Ok(Some((slot.into(), receipt)))
}
