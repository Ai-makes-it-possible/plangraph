//! Leg probes run in their own temporary folders. A process left working there is an orphan of
//! ours, and a folder nothing uses any more is removed, under the same switch as every signal.
use super::{
    check_time,
    ownership::{selected, Run, Selection},
    processes::{Process, Snapshot},
    Backend, Policy,
};
use crate::disk_hygiene;
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// The name the leg probe gives its folder.
const PREFIX: &str = "plangraph-leg-probe-";
/// `/proc/stat` gives the boot time without its fraction of a second, so a computed process start
/// can lie this much before the true one, and one tick more for the start counted in whole ticks.
const BOOT_SECOND: f64 = 1.0;

/// Each entry of a tree by path: device, inode, size and change time. A copy can keep the
/// modification time of what it overwrites; it cannot set the change time back.
type Entries = BTreeMap<PathBuf, (u64, u64, u64, i64, i64)>;

#[derive(Debug)]
pub(super) struct ProbeFolder {
    pub path: PathBuf,
    pub born: f64,
    /// The latest change anywhere in the folder; `None` when the tree could not be read.
    pub changed: Option<f64>,
    /// The folder and everything in it as listed; removal compares them again.
    pub entries: Entries,
    /// The folder is gone and a process still works in it.
    pub removed: bool,
}

impl ProbeFolder {
    /// Read one real folder of this user. A folder whose own times cannot be read is not listed.
    pub(super) fn listed(
        path: PathBuf,
        meta: &fs::Metadata,
        removed: bool,
        end: Instant,
    ) -> Option<Self> {
        // SAFETY: geteuid does not dereference pointers.
        let uid = unsafe { libc::geteuid() };
        (meta.is_dir() && meta.uid() == uid).then_some(())?;
        // A removed folder is empty, so its own time is the latest.
        let (changed, entries) = if removed {
            (seconds(meta.modified()), Entries::new())
        } else {
            let (newest, entries) = contents(&path, end).unzip();
            let entries = entries.unwrap_or_default();
            // The owner and birth time hold only for the directory that `meta` was read from.
            let first = (meta.dev(), meta.ino());
            if entries
                .get(&path)
                .is_some_and(|row| (row.0, row.1) != first)
            {
                return None;
            }
            (newest.flatten(), entries)
        };
        Some(Self {
            born: seconds(meta.created())?,
            changed,
            path,
            entries,
            removed,
        })
    }

    /// Whether the name still holds the listed folder, with every entry as it was listed.
    pub(super) fn unchanged(&self, end: Instant) -> bool {
        contents(&self.path, end).is_some_and(|(_, entries)| entries == self.entries)
    }
}

/// The latest modification in the tree and what each entry is; links are not followed.
fn contents(path: &Path, end: Instant) -> Option<(Option<f64>, Entries)> {
    let mut entries = Entries::new();
    let (_, newest) = disk_hygiene::scan_with(
        path,
        &mut |_| Instant::now() < end,
        &mut |entry| {
            let meta = entry.symlink_metadata()?;
            let (size, at) = (meta.size(), (meta.ctime(), meta.ctime_nsec()));
            entries.insert(entry.into(), (meta.dev(), meta.ino(), size, at.0, at.1));
            Ok(())
        },
        &|_| Ok(true),
    )
    .ok()?;
    Some((seconds(Ok(newest)), entries))
}

fn seconds(time: io::Result<SystemTime>) -> Option<f64> {
    Some(time.ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64())
}

/// The probe folder directly in `root` that a process still works in after its removal: `link`
/// is the kernel's name for that working folder, and nothing carries the name now.
pub(super) fn removed_cwd(root: &Path, link: &Path) -> Option<PathBuf> {
    let name = link.as_os_str().as_bytes().strip_suffix(b" (deleted)")?;
    let path = PathBuf::from(OsStr::from_bytes(name));
    (path.parent()? == root.canonicalize().ok()?
        && path.file_name()?.to_str()?.starts_with(PREFIX)
        && path
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound))
    .then_some(path)
}

/// List the probe folders of this user directly in `root`: the real folders that carry the probe
/// prefix, then the removed ones that a process still works in. The listing is part of the pass
/// and ends with its budget.
pub(super) fn folders(root: &Path, end: Instant) -> io::Result<Vec<ProbeFolder>> {
    let Ok(entries) = root.canonicalize().and_then(fs::read_dir) else {
        return Ok(Vec::new());
    };
    let mut folders = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        check_time(end)?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(PREFIX))
        {
            continue;
        }
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        folders.extend(ProbeFolder::listed(entry.path(), &meta, false, end));
    }
    for process in fs::read_dir("/proc").into_iter().flatten().flatten() {
        check_time(end)?;
        let link = process.path().join("cwd");
        let Some(path) = fs::read_link(&link)
            .ok()
            .and_then(|cwd| removed_cwd(root, &cwd))
        else {
            continue;
        };
        if folders.iter().any(|folder| folder.path == path) {
            continue;
        }
        // The link still opens the removed folder, so its times stay readable.
        folders.extend(
            fs::metadata(&link)
                .ok()
                .filter(|meta| meta.nlink() == 0)
                .and_then(|meta| ProbeFolder::listed(path, &meta, true, end)),
        );
    }
    folders.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(folders)
}

/// A process in a service's cgroup is that service's own, whoever its parent is. The user's
/// manager is itself a service, so only the units around or below it count.
fn supervised(group: &Path) -> bool {
    group.components().any(|part| {
        let name = part.as_os_str().to_string_lossy();
        name.ends_with(".service") && !name.starts_with("user@")
    })
}

/// Prove a group to be orphans of one probe by its working folder and start time. A process
/// whose launcher is alive belongs to that launcher.
pub(super) fn select(
    policy: &Policy,
    snapshot: &Snapshot,
    members: &[&Process],
    relevant: &[&Run],
    folder: &ProbeFolder,
) -> Result<Selection, Cow<'static, str>> {
    for process in members {
        if process.cgroup.as_deref().is_some_and(supervised) {
            return Err("live supervising service cannot be excluded".into());
        }
        if !process
            .cwd
            .as_deref()
            .is_some_and(|cwd| cwd.starts_with(&folder.path))
        {
            return Err("probe process works outside its probe folder".into());
        }
        // Each member passes the protected-project veto, not only the one that matched.
        if !process
            .path(policy)
            .is_some_and(|path| path.starts_with(&folder.path))
        {
            return Err("probe process works in a protected or unverifiable path".into());
        }
        let (started, born) = (snapshot.started(process), folder.born);
        let early = BOOT_SECOND + 1.0 / snapshot.ticks_per_second as f64;
        if started < born - early || started > born + policy.min_age as f64 {
            let apart = started - born;
            return Err(format!(
                "probe process start time does not match its probe folder: started {started:.3}, \
                 folder born {born:.3}, difference {apart:+.3} s"
            )
            .into());
        }
        if !snapshot.older_than(process, policy.min_age) {
            return Err("probe process is too young".into());
        }
        let parent = process.stat.parent;
        // An orphan is adopted by init or by the user's service manager.
        let adopted = parent == 1
            || snapshot
                .processes
                .get(&parent)
                .is_some_and(|row| row.program() == "systemd");
        if !adopted && !members.iter().any(|member| member.stat.pid == parent) {
            return Err("probe process still has a live parent".into());
        }
        if process
            .owner
            .as_ref()
            .is_some_and(|owner| !relevant.iter().any(|run| &run.record == owner))
        {
            return Err("conflicting or unknown run ownership".into());
        }
    }
    if relevant.iter().any(|run| !run.released(snapshot)) {
        return Err("run still owns the group or activation is uncertain".into());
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
    let Some(changed) = folder.changed else {
        return Some("probe folder cannot be read");
    };
    if now - folder.born.max(changed) <= policy.min_age as f64 {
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
    for folder in policy.probes.iter().filter(|folder| !folder.removed) {
        check_time(end)?;
        let (outcome, reason) = match keeps(policy, &snapshot, &runs, folder) {
            Some(reason) => ("protected", Some(reason.to_owned())),
            // A report promises only what the removal would not refuse.
            None if !policy.apply => match backend.check_folder(folder, end) {
                Ok(()) => ("would-remove", None),
                Err(error) => ("protected", Some(error.to_string())),
            },
            None => match backend.remove_folder(folder, end) {
                Ok(()) => ("removed", None),
                Err(error) => ("removal-error", Some(error.kind().to_string())),
            },
        };
        let name = folder.path.file_name().unwrap_or_default();
        output(json!({"outcome": outcome, "reason": reason,
            "probe_folder": name.to_string_lossy()}));
    }
    // A check that ran out of time gave no verdict, also on the last folder.
    check_time(end)
}
