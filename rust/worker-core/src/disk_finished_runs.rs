//! Scheduled cleanup of terminal native run worktrees, while retaining their run records.
use crate::{
    cleanup_policy::{self, Policy},
    disk_hygiene::{git_by, scan_hygiene_tree, Guards, HygieneInventory, Report, HYGIENE_IDLE},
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
    let free = |_: &Path| Ok(false);
    sweep_finished_runs_with_units(
        state,
        pins,
        now,
        end,
        apply,
        inventory,
        managed,
        free,
        &|| true,
    )
}

/// Sweep terminal run checkouts after rechecking unit references and checkout ownership.
#[allow(clippy::too_many_arguments)]
pub fn sweep_finished_runs_with_units(
    state: &Path,
    pins: &Path,
    now: SystemTime,
    end: Instant,
    apply: bool,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
    managed: &[PathBuf],
    referenced_by_unit: impl Fn(&Path) -> io::Result<bool>,
    unlink: &dyn Fn() -> bool,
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
    let mut reader_failed = false;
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
            let Some((repo, row)) = owner(&run, &worktree, Some(end))? else {
                return Ok(None);
            };
            let ended = !registry_unavailable && ended_locally(&row);
            let old_enough = now.duration_since(meta.modified()?).unwrap_or_default() > IDLE;
            if !finished && !ended && !old_enough {
                return Ok(None);
            }
            Policy::load()?.check_until(&worktree, Some(&repo), Some(end))?;
            if guards.protects(&worktree) {
                return Err(io::Error::other("pinned or in use"));
            }
            let _creation;
            let _writer;
            if apply {
                _creation = worktree::mutation_lock(&repo).map_err(io::Error::other)?;
                _writer = reap_run_dirs::lock_writer(&run)?;
                if !owner(&run, &worktree, Some(end))?
                    .is_some_and(|fresh| fresh.0 == repo && fresh.1 == row)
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
            let published = ended
                && (registration.branch.is_some()
                    || (row["final_head"] == registration.head
                        && row["base_sha"]
                            .as_str()
                            .is_some_and(|base| base != registration.head)));
            let merged_tip = published
                && match require_merged_main(&repo, &registration.head, end) {
                    Ok(()) => true,
                    // A check that ran out of time says nothing about the merge.
                    Err(error) if error.kind() == io::ErrorKind::TimedOut => return Err(error),
                    Err(_) => false,
                };
            let bypass_idle = finished || merged_tip;
            if !bypass_idle && !old_enough {
                return Ok(None);
            }
            reap_journal::check_mounts(&worktree)?;
            merged_sweep::verify_checkout_by(&registration, Some(end))?;
            verify_published_head(&repo, &registration.head, end)?;
            let (bytes, newest) = scan_hygiene_tree(&worktree, end)?;
            let idle = if bypass_idle { HYGIENE_IDLE } else { IDLE };
            if now.duration_since(newest).unwrap_or_default() <= idle {
                return Ok(None);
            }
            reap_journal::verify_restore_objects(&repo, &registration.head, Some(end))?;
            if referenced_by_unit(&worktree)? {
                return Err(io::Error::other("unit references run worktree"));
            }
            let processes = inventory(end).inspect_err(|_| reader_failed = true)?;
            if processes.blocks(&worktree) || Instant::now() >= end {
                return Err(io::Error::other(
                    "process inventory or cleanup budget protects run",
                ));
            }
            if apply {
                verify_published_head(&repo, &registration.head, end)?;
                if merged_tip && !finished {
                    require_merged_main(&repo, &registration.head, end)?;
                }
                let remove = || {
                    cleanup_policy::remove_until(
                        &worktree,
                        Some(&repo),
                        Some(state),
                        "finished-run-worktree",
                        Some(end),
                        || {
                            let head = git_by(&worktree, &["rev-parse", "HEAD"], Some(end))?;
                            if head.trim() != registration.head {
                                return Err(io::Error::other("run worktree HEAD changed"));
                            }
                            merged_sweep::verify_checkout_by(&registration, Some(end))?;
                            let remove = ["worktree", "remove", "--", &registration.path];
                            cleanup_policy::last_step(Some(end), unlink, || {
                                crate::git::git(&repo, &remove)
                                    .map(drop)
                                    .map_err(io::Error::other)
                            })
                        },
                    )
                };
                if let Some(registry) = &mut registry {
                    work_copies::ending(&mut registry.connection, &registry.host, &worktree)?;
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
                    crate::hygiene_watchdog::freed(bytes);
                }
                if apply {
                    report.freed_bytes = report.freed_bytes.saturating_add(bytes);
                    let total = freed.entry(device).or_default();
                    *total = total.saturating_add(bytes);
                } else {
                    report.projected.project(&worktree, bytes);
                }
            }
            Ok(None) => {}
            Err(error) => report.skip_failed(&worktree, "", &error),
        }
        if reader_failed {
            break;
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
fn verify_published_head(repo: &Path, head: &str, end: Instant) -> io::Result<()> {
    // Ignore origin's default-branch alias. Ask for one extra match in case it appears first.
    let references = git_by(
        repo,
        &[
            "--no-replace-objects",
            "for-each-ref",
            "--count=2",
            "--format=%(refname)",
            &format!("--contains={head}"),
            "refs/remotes/origin/",
        ],
        Some(end),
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

/// Require the saved tip to be contained in the repository's local main tracking branch.
fn require_merged_main(repo: &Path, head: &str, end: Instant) -> io::Result<()> {
    git_by(
        repo,
        &[
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            head,
            "refs/remotes/origin/main",
        ],
        Some(end),
    )
    .map(drop)
    .map_err(|error| match error.kind() {
        io::ErrorKind::TimedOut => error,
        _ => io::Error::other("run worktree HEAD is not contained in origin/main"),
    })
}

/// Read the terminal run and its recorded checkout and repository identity.
pub(crate) fn owner(
    run: &Path,
    checkout: &Path,
    end: Option<Instant>,
) -> io::Result<Option<(PathBuf, serde_json::Value)>> {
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
    Policy::load()?.check_until(checkout, Some(repo), end)?;
    Ok(Some((repo.canonicalize()?, row)))
}

/// Confirm a terminal native run with a recorded end and no live recorded processes.
fn ended_locally(row: &serde_json::Value) -> bool {
    row["run_kind"] == "native-codex"
        && row["ended"].as_f64().is_some_and(|time| time > 0.0)
        && ["pid", "supervisor_pid"].into_iter().all(|key| {
            if row[key].is_null() {
                return true;
            }
            let Some(pid) = row[key]
                .as_u64()
                .and_then(|id| i32::try_from(id).ok())
                .filter(|id| *id > 0)
            else {
                return false;
            };
            let recorded_start = match key {
                "pid" => row["pid_start"].as_u64(),
                _ => row["supervisor_pid_start"].as_u64(),
            };
            if let Some((before, actual)) = recorded_start.zip(
                crate::run::group_unix::proc_start_time(Path::new("/proc"), pid as u32),
            ) {
                return actual != before;
            }
            // SAFETY: signal 0 only queries the process and does not deliver a signal.
            (unsafe { libc::kill(pid, 0) == -1 })
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        })
}

/// Resolve a run's recorded checkout in either managed layout or its state directory.
pub(crate) fn checkout(run: &Path, managed: &[PathBuf]) -> PathBuf {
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
