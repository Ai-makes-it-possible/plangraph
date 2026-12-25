//! What a run record says about its checkout: who owns it and whether the run ended.
use crate::{cleanup_policy::Policy, sweep_runs};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};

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
pub(super) fn ended_locally(row: &serde_json::Value) -> bool {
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
