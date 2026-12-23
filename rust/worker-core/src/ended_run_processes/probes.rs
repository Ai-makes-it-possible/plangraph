//! Leg probes run in their own temporary folders. A process left working there is an orphan of
//! ours, and a folder nothing uses any more is removed, under the same switch as every signal.
use super::{
    check_time,
    ownership::{selected, Run, Selection},
    processes::{Process, Snapshot},
    Backend, Policy,
};
use serde_json::{json, Value};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// The name the leg probe gives its folder.
const PREFIX: &str = "plangraph-leg-probe-";
/// Kernel process start times and file times are rounded differently.
const CLOCK_SLACK: f64 = 1.0;

#[derive(Debug)]
pub(super) struct ProbeFolder {
    pub path: PathBuf,
    pub born: f64,
    pub changed: f64,
}

/// List the real folders of this user that carry the probe prefix, directly in `root`. A folder
/// whose times cannot be read is not listed, so it and its processes stay.
pub(super) fn folders(root: &Path) -> Vec<ProbeFolder> {
    // SAFETY: geteuid does not dereference pointers.
    let uid = unsafe { libc::geteuid() };
    let seconds = |time: io::Result<SystemTime>| {
        Some(time.ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64())
    };
    let Ok(entries) = root.canonicalize().and_then(fs::read_dir) else {
        return Vec::new();
    };
    let mut folders: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()?
                .starts_with(PREFIX)
                .then_some(())?;
            let meta = entry.path().symlink_metadata().ok()?;
            (meta.is_dir() && meta.uid() == uid).then_some(())?;
            Some(ProbeFolder {
                path: entry.path(),
                born: seconds(meta.created())?,
                changed: seconds(meta.modified())?,
            })
        })
        .collect();
    folders.sort_by(|a, b| a.path.cmp(&b.path));
    folders
}

/// Prove a group to be orphans of one probe by its working folder and start time. A process
/// whose launcher is alive belongs to that launcher.
pub(super) fn select(
    policy: &Policy,
    snapshot: &Snapshot,
    members: &[&Process],
    relevant: &[&Run],
    folder: &ProbeFolder,
) -> Result<Selection, &'static str> {
    for process in members {
        if !process
            .cwd
            .as_deref()
            .is_some_and(|cwd| cwd.starts_with(&folder.path))
        {
            return Err("probe process works outside its probe folder");
        }
        let started = snapshot.started(process);
        if started < folder.born - CLOCK_SLACK || started > folder.born + policy.min_age as f64 {
            return Err("probe process start time does not match its probe folder");
        }
        if !snapshot.older_than(process, policy.min_age) {
            return Err("probe process is too young");
        }
        let parent = process.stat.parent;
        // An orphan is adopted by init or by the user's service manager.
        let adopted = parent == 1
            || snapshot
                .processes
                .get(&parent)
                .is_some_and(|row| row.program() == "systemd");
        if !adopted && !members.iter().any(|member| member.stat.pid == parent) {
            return Err("probe process still has a live parent");
        }
        if process
            .owner
            .as_ref()
            .is_some_and(|owner| !relevant.iter().any(|run| &run.record == owner))
        {
            return Err("conflicting or unknown run ownership");
        }
    }
    if relevant.iter().any(|run| !run.released(snapshot)) {
        return Err("run still owns the group or activation is uncertain");
    }
    Ok(selected(members, None, None))
}

/// Why a probe folder stays; `None` once nothing needs it.
pub(super) fn keeps(
    policy: &Policy,
    snapshot: &Snapshot,
    runs: &[Run],
    folder: &ProbeFolder,
) -> Option<&'static str> {
    let now = snapshot.boot_time + snapshot.uptime_ticks as f64 / snapshot.ticks_per_second as f64;
    let text = folder.path.to_string_lossy();
    let uses = |process: &Process| {
        process
            .cwd
            .as_deref()
            .is_some_and(|cwd| cwd.starts_with(&folder.path))
            || process
                .argv
                .iter()
                .any(|arg| arg.to_string_lossy().contains(&*text))
    };
    if now - folder.born.max(folder.changed) <= policy.min_age as f64 {
        Some("probe folder is recent")
    } else if snapshot
        .processes
        .values()
        .any(|process| !process.stat.exited() && uses(process))
    {
        Some("a process still uses it")
    } else if runs.iter().any(|run| {
        !run.released(snapshot) && run.paths.iter().any(|path| path.starts_with(&folder.path))
    }) {
        Some("a run still owns it")
    } else {
        None
    }
}

/// Report or remove each leftover probe folder, one log row each.
pub(super) fn retire(
    policy: &Policy,
    backend: &impl Backend,
    end: Instant,
    output: &mut impl FnMut(Value),
) -> io::Result<()> {
    if policy.probes.is_empty() {
        return Ok(());
    }
    // Read again: this pass may just have ended the processes that held a folder.
    let snapshot = backend.snapshot(end)?;
    let runs = backend.runs(end)?;
    for folder in &policy.probes {
        check_time(end)?;
        let (outcome, reason) = match keeps(policy, &snapshot, &runs, folder) {
            Some(reason) => ("protected", Some(reason.to_owned())),
            None if !policy.apply => ("would-remove", None),
            None => match backend.remove_folder(&folder.path) {
                Ok(()) => ("removed", None),
                Err(error) => ("removal-error", Some(error.kind().to_string())),
            },
        };
        let name = folder.path.file_name().unwrap_or_default();
        output(json!({"outcome": outcome, "reason": reason,
            "probe_folder": name.to_string_lossy()}));
    }
    Ok(())
}
