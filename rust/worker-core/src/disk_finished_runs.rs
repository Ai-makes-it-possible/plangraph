//! Scheduled cleanup of terminal native run worktrees, while retaining their run records.
use crate::{
    cleanup_policy::{self, Policy},
    disk_hygiene::{git, scan_until, Guards, HygieneInventory, Report},
    disk_runtime, merged_sweep, reap_journal, reap_run_dirs, sweep_runs, worktree,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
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
    sweep_finished_runs_in(state, pins, &[], now, end, apply, inventory, |_| Ok(false))
        .map(|(report, _)| report)
}

/// Sweep locally owned run worktrees in state and on managed worktree drives.
#[allow(clippy::too_many_arguments)]
pub fn sweep_finished_runs_in(
    state: &Path,
    pins: &Path,
    worktree_roots: &[PathBuf],
    now: SystemTime,
    end: Instant,
    apply: bool,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
    referenced_by_unit: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<(Report, BTreeMap<u64, u64>)> {
    let mut report = Report {
        dry_run: !apply,
        ..Report::default()
    };
    let mut by_device = BTreeMap::<u64, u64>::new();
    let root = state.join("runs");
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((report, by_device)),
        Err(error) => return Err(error),
    };
    reap_journal::directory(&root)?;
    let guards = Guards::load(pins, state)?;
    for entry in entries {
        if Instant::now() >= end {
            report
                .skipped
                .push("finished run worktrees: discovery budget exhausted".into());
            break;
        }
        let entry = entry?;
        let run = entry.path();
        let Some(worktree) = std::iter::once(run.join("worktree"))
            .chain(
                worktree_roots
                    .iter()
                    .map(|root| root.join(entry.file_name())),
            )
            .find(|tree| {
                tree.join(".git")
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_file())
            })
        else {
            continue;
        };
        let result = (|| -> io::Result<Option<(u64, u64)>> {
            reap_journal::directory(&run)?;
            let meta = reap_journal::directory(&worktree)?;
            let Some((repo, record)) = owner(&run, &worktree)? else {
                return Ok(None);
            };
            let ended = ended_locally(&record);
            Policy::load()?.check(&worktree, Some(&repo))?;
            if guards.protects(&worktree) {
                return Err(io::Error::other("pinned or in use"));
            }
            let _creation;
            let _writer;
            if apply {
                _creation = worktree::mutation_lock(&repo).map_err(io::Error::other)?;
                _writer = reap_run_dirs::lock_writer(&run)?;
                if !owner(&run, &worktree)?
                    .is_some_and(|fresh| fresh.0 == repo && fresh.1 == record)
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
            let merged_run_tip = ended
                && (registration.branch.is_some()
                    || (record["final_head"] == registration.head
                        && record["base_sha"]
                            .as_str()
                            .is_some_and(|base| base != registration.head)));
            if !merged_run_tip && now.duration_since(meta.modified()?).unwrap_or_default() <= IDLE {
                return Ok(None);
            }
            reap_journal::check_mounts(&worktree)?;
            merged_sweep::verify_checkout(&registration)?;
            require_merged(&repo, &registration.head)?;
            let (bytes, newest) = scan_until(&worktree, &mut |_| Instant::now() < end)?;
            if !merged_run_tip && now.duration_since(newest).unwrap_or_default() <= IDLE {
                return Ok(None);
            }
            if referenced_by_unit(&worktree)?
                || in_use(&worktree, &run, merged_run_tip, inventory(end), end)?
                || Instant::now() >= end
            {
                return Err(io::Error::other(
                    "process inventory or cleanup budget protects run",
                ));
            }
            if apply {
                merged_sweep::verify_checkout(&registration)?;
                require_merged(&repo, &registration.head)?;
                cleanup_policy::remove(
                    &worktree,
                    Some(&repo),
                    Some(state),
                    "finished-run-worktree",
                    || {
                        crate::git::git(&repo, &["worktree", "remove", "--", &registration.path])
                            .map(drop)
                            .map_err(io::Error::other)
                    },
                )?;
            }
            Ok(Some((crate::disk_hygiene::file_identity(&meta).0, bytes)))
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
                    let total = by_device.entry(device).or_default();
                    *total = total.saturating_add(bytes);
                }
            }
            Ok(None) => {}
            Err(error) => report
                .skipped
                .push(format!("{}: {error}", worktree.display())),
        }
    }
    Ok((report, by_device))
}

/// Require the checked-out tip to be reachable from the repository's local origin/main ref.
fn require_merged(repo: &Path, head: &str) -> io::Result<()> {
    git(
        repo,
        &[
            "merge-base",
            "--is-ancestor",
            head,
            "refs/remotes/origin/main",
        ],
    )
    .map(drop)
    .map_err(|_| io::Error::other("run worktree HEAD is not contained in origin/main"))
}

/// Read the terminal run and its recorded checkout and repository identity.
fn owner(run: &Path, checkout: &Path) -> io::Result<Option<(PathBuf, Value)>> {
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
    Ok(Some((repo.canonicalize()?, row)))
}

/// Confirm a terminal native run with a recorded end and no live recorded processes.
fn ended_locally(row: &Value) -> bool {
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

/// A failed inventory only permits the narrow terminal-writer proof. Preserve readable vetoes.
fn in_use(
    worktree: &Path,
    run: &Path,
    ended: bool,
    inventory: io::Result<HygieneInventory>,
    end: Instant,
) -> io::Result<bool> {
    match inventory {
        Ok(rows)
            if rows.blocking_reason(worktree, Path::new(""), &[]) != Some("probe_unavailable") =>
        {
            Ok(rows.blocks(worktree))
        }
        result
            if ended
                && run
                    .join("writer-supervisor.lock")
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_file()) =>
        {
            if result
                .as_ref()
                .err()
                .is_some_and(|error| error.kind() == io::ErrorKind::TimedOut)
            {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(disk_runtime::run_worktree_references(end)?.blocks(worktree))
        }
        result => result.map(|rows| rows.blocks(worktree)),
    }
}
