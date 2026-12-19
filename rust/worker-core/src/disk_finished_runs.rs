//! Scheduled cleanup of terminal native run worktrees, while retaining their run records.
use crate::{
    cleanup_policy::{self, Policy},
    disk_hygiene::{git, scan_until, Guards, HygieneInventory, Report},
    merged_sweep, reap_journal, reap_run_dirs, sweep_runs, work_copies, worktree,
};
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const IDLE: Duration = Duration::from_secs(3 * 86_400);

/// Find terminal native runs across repositories, rechecking ownership under the writer and
/// worktree locks before removing any checkout. Keeps logs and refs for the approved reaper.
pub fn sweep_finished_runs(
    state: &Path,
    pins: &Path,
    now: SystemTime,
    end: Instant,
    apply: bool,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
) -> io::Result<Report> {
    sweep_finished_runs_in(state, pins, now, end, apply, inventory, &[]).map(|(report, _)| report)
}

/// Reap configured work-root checkouts and report the released bytes per filesystem.
pub fn sweep_finished_runs_in(
    state: &Path,
    pins: &Path,
    now: SystemTime,
    end: Instant,
    apply: bool,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
    managed: &[PathBuf],
) -> io::Result<(Report, BTreeMap<u64, u64>)> {
    let mut freed = BTreeMap::<u64, u64>::new();
    let mut report = Report {
        dry_run: !apply,
        ..Report::default()
    };
    let root = state.join("runs");
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((report, freed)),
        Err(error) => return Err(error),
    };
    reap_journal::directory(&root)?;
    let guards = Guards::load(pins, state)?;
    let mut registry_unavailable = false;
    let mut registry = match registered_copies() {
        Ok(registry) => registry,
        Err(error) => {
            registry_unavailable = true;
            report
                .skipped
                .push(format!("work-copy registry unavailable: {error}"));
            None
        }
    };
    for entry in entries {
        if Instant::now() >= end {
            report
                .skipped
                .push("finished run worktrees: discovery budget exhausted".into());
            break;
        }
        let run = entry?.path();
        let worktree = checkout(&run, managed);
        if registry_unavailable && worktree != run.join("worktree") {
            continue;
        }
        if !worktree
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file())
        {
            continue;
        }
        let result = (|| -> io::Result<Option<(u64, u64)>> {
            use work_copies::CopyState;
            let finished = match registry
                .as_ref()
                .and_then(|registry| registry.states.get(&worktree))
            {
                Some(CopyState::Ended | CopyState::Merged) => true,
                Some(CopyState::Orphan) => {
                    return Err(io::Error::other("registry has no verified end state"));
                }
                // Main's native writers do not update the registry. The run record,
                // the idle window, and the ownership locks still prove eligibility.
                Some(CopyState::Live) | None => false,
            };
            reap_journal::directory(&run)?;
            let meta = reap_journal::directory(&worktree)?;
            if !finished && now.duration_since(meta.modified()?).unwrap_or_default() <= IDLE {
                return Ok(None);
            }
            let Some(repo) = owner(&run, &worktree)? else {
                return Ok(None);
            };
            Policy::load()?.check(&worktree, Some(&repo))?;
            if guards.protects(&worktree) {
                return Err(io::Error::other("pinned or in use"));
            }
            let _creation;
            let _writer;
            if apply {
                _creation = worktree::mutation_lock(&repo).map_err(io::Error::other)?;
                _writer = reap_run_dirs::lock_writer(&run)?;
                if owner(&run, &worktree)?.as_deref() != Some(&repo)
                    || Guards::load(pins, state)?.protects(&worktree)
                    || !reap_journal::directory(&worktree).is_ok_and(|fresh| {
                        crate::disk_hygiene::file_identity(&fresh)
                            == crate::disk_hygiene::file_identity(&meta)
                    })
                {
                    return Err(io::Error::other("run worktree changed"));
                }
            }
            let registration = merged_sweep::inventory(&repo)?
                .into_iter()
                .find(|tree| {
                    !tree.is_main && tree.protection.is_none() && Path::new(&tree.path) == worktree
                })
                .ok_or_else(|| io::Error::other("linked worktree unavailable or locked"))?;
            reap_journal::check_mounts(&worktree)?;
            merged_sweep::verify_checkout(&registration)?;
            verify_published_head(&repo, &registration.head)?;
            let (bytes, newest) = scan_until(&worktree, &mut |_| Instant::now() < end)?;
            if !finished && now.duration_since(newest).unwrap_or_default() <= IDLE {
                return Ok(None);
            }
            reap_journal::verify_restore_objects(&repo, &registration.head, Some(end))?;
            if inventory(end)?.blocks(&worktree) || Instant::now() >= end {
                return Err(io::Error::other(
                    "process inventory or cleanup budget protects run",
                ));
            }
            if apply {
                verify_published_head(&repo, &registration.head)?;
                let remove = || {
                    cleanup_policy::remove(
                        &worktree,
                        Some(&repo),
                        Some(state),
                        "finished-run-worktree",
                        || {
                            if git(&worktree, &["rev-parse", "HEAD"])?.trim() != registration.head {
                                return Err(io::Error::other("run worktree HEAD changed"));
                            }
                            crate::git::git(
                                &repo,
                                &["worktree", "remove", "--", &registration.path],
                            )
                            .map(drop)
                            .map_err(io::Error::other)
                        },
                    )
                };
                if let Some(registry) = &mut registry {
                    work_copies::remove_registered(
                        &mut registry.connection,
                        &registry.host,
                        &worktree,
                        remove,
                    )?;
                } else {
                    remove()?;
                }
            }
            Ok(Some((meta.dev(), bytes)))
        })();
        match result {
            Ok(Some((device, bytes))) => {
                report.actions.push(format!(
                    "{} {} bytes={bytes}",
                    if apply { "removed" } else { "would-remove" },
                    worktree.display()
                ));
                if apply {
                    report.freed_bytes = report.freed_bytes.saturating_add(bytes);
                    let total = freed.entry(device).or_default();
                    *total = total.saturating_add(bytes);
                }
            }
            Ok(None) => {}
            Err(error) => report
                .skipped
                .push(format!("{}: {error}", worktree.display())),
        }
    }
    Ok((report, freed))
}

struct RegisteredCopies {
    connection: work_copies::Registry,
    host: String,
    states: BTreeMap<PathBuf, work_copies::CopyState>,
}

/// Load local registry evidence once and retain the connection for committed removals.
fn registered_copies() -> io::Result<Option<RegisteredCopies>> {
    let Some(mut connection) = work_copies::Registry::configured()? else {
        return Ok(None);
    };
    let host = work_copies::local_host()?;
    let states = connection
        .local_copies(&host)?
        .into_iter()
        .filter(|row| row.present)
        .map(|row| (row.path, row.state))
        .collect();
    Ok(Some(RegisteredCopies {
        connection,
        host,
        states,
    }))
}

/// Require local evidence of publication to origin, including a pushed lane awaiting merge.
fn verify_published_head(repo: &Path, head: &str) -> io::Result<()> {
    // Ignore origin's default-branch alias. Ask for one extra match in case it appears first.
    let references = git(
        repo,
        &[
            "--no-replace-objects",
            "for-each-ref",
            "--count=2",
            "--format=%(refname)",
            &format!("--contains={head}"),
            "refs/remotes/origin/",
        ],
    )?;
    if !references
        .lines()
        .any(|reference| reference != "refs/remotes/origin/HEAD")
    {
        return Err(io::Error::other(
            "run worktree HEAD has no origin tracking ref",
        ));
    }
    Ok(())
}

/// Read the terminal run and its recorded checkout and repository identity.
fn owner(run: &Path, checkout: &Path) -> io::Result<Option<PathBuf>> {
    let path = run.join("record.json");
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("run record is not a regular file"));
    }
    let row: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
    if !sweep_runs::finished(&row)? || crate::run::review_signal::is_origin_copy(&row) {
        return Ok(None);
    }
    if !sweep_runs::paths(&row)?.iter().any(|path| path == checkout) {
        return Err(io::Error::other("run checkout ownership unavailable"));
    }
    let repo = row["repo"]
        .as_str()
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("run repository ownership unavailable"))?;
    Policy::load()?.check(checkout, Some(repo))?;
    Ok(Some(repo.canonicalize()?))
}

/// Resolve a run's recorded checkout in either managed layout or its state directory.
fn checkout(run: &Path, managed: &[PathBuf]) -> PathBuf {
    let legacy = run.join("worktree");
    if managed.is_empty() || legacy.exists() {
        return legacy;
    }
    let recorded = (|| {
        let id = run.file_name()?.to_str()?;
        if !crate::run::record::valid_run_id(id) {
            return None;
        }
        let path = run.join("record.json");
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let row: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let tree = PathBuf::from(row["cwd"].as_str()?);
        if tree.canonicalize().ok()? != tree {
            return None;
        }
        managed.iter().find_map(|root| {
            let relative = tree.strip_prefix(root).ok()?;
            if relative == Path::new(id) {
                return Some(tree.clone());
            }
            let project = relative.iter().next()?.to_str()?;
            let runs = crate::work_disks::project_root(
                root,
                project,
                crate::work_disks::CheckoutKind::Runs,
            )
            .ok()?;
            (runs.join(id) == tree).then(|| tree.clone())
        })
    })();
    recorded.unwrap_or(legacy)
}
