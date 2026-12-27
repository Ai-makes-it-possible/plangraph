//! Pause owned Cargo builds on held work devices and resume only recorded tasks.
use super::{lockfile, read, record_io, LOCK};
use crate::{
    disk_runtime::{process_stat, ProcStat},
    private_targets::process_cargo_path,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const JOURNAL: &str = "disk-paused-builds.json";

/// Read the boot identity shared by the pause journal and stopped-build monitor.
pub(super) fn boot_id() -> io::Result<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
}

#[cfg(test)]
#[path = "disk_pressure_builds_tests.rs"]
mod tests;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Task {
    pid: u32,
    started: u64,
    device: u64,
}

#[derive(Serialize, Deserialize)]
struct Paused {
    boot: String,
    tasks: Vec<Task>,
}

/// Reconcile pauses after the pressure sample has been saved and cleanup requested.
pub fn control_builds(state: &Path, roots: &[PathBuf], enabled: bool) -> io::Result<()> {
    control_with_ancestry(state, roots, enabled, sampler_ancestry)
}

fn control_with_ancestry(
    state: &Path,
    roots: &[PathBuf],
    enabled: bool,
    probe_ancestry: impl FnOnce() -> io::Result<BTreeSet<u32>>,
) -> io::Result<()> {
    let journal = state.join(JOURNAL);
    if !enabled && matches!(journal.try_exists(), Ok(false)) {
        return Ok(());
    }
    let _lock = lockfile::try_lock(&state.join(LOCK))
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("disk pressure sampler already running"))?;
    let held: BTreeSet<_> = if enabled {
        read(state)?
            .devices
            .into_iter()
            .filter_map(|(device, row)| row.held_since.is_some().then_some(device))
            .collect()
    } else {
        BTreeSet::new()
    };

    let boot = boot_id()?;
    let saved = match fs::read(&journal) {
        Ok(bytes) => serde_json::from_slice::<Paused>(&bytes).map_err(io::Error::from),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Paused {
            boot: boot.clone(),
            tasks: Vec::new(),
        }),
        Err(error) => Err(error),
    };
    let mut paused = match saved {
        Ok(paused) => paused,
        Err(error) => {
            eprintln!("disk pressure: pause journal unavailable, retrying next tick: {error}");
            return Ok(());
        }
    };
    let had_tasks = !paused.tasks.is_empty();
    if paused.boot != boot {
        paused = Paused {
            boot,
            tasks: Vec::new(),
        };
    }
    let save =
        |paused: &Paused| record_io::atomic_write_private(&journal, &serde_json::to_vec(paused)?);
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    let selecting = !held.is_empty() && !roots.is_empty();
    let retrying = paused.tasks.iter().any(|task| held.contains(&task.device));
    let ancestry = if selecting || retrying {
        probe_ancestry()?
    } else {
        BTreeSet::new()
    };
    let mut recovery_error = None;
    paused.tasks.retain(|task| {
        let held = held.contains(&task.device) && !ancestry.contains(&task.pid);
        let result = keep_paused(task.open(uid), held, |fd, kind| {
            let signalled = signal(fd, kind)?;
            if signalled && kind == libc::SIGCONT {
                eprintln!(
                    "disk pressure: resumed build task {} on device {}",
                    task.pid, task.device
                );
            }
            Ok(signalled)
        });
        match result {
            Ok(keep) => keep,
            Err(error) => {
                recovery_error.get_or_insert(error);
                true
            }
        }
    });
    if had_tasks {
        save(&paused)?;
    }
    if let Some(error) = recovery_error {
        return Err(error);
    }
    if !selecting {
        return Ok(());
    }

    let end = Instant::now() + Duration::from_secs(4);
    for build in youngest_builds(&held, roots, &paused.tasks, &ancestry, uid, end)? {
        if Instant::now() >= end {
            break;
        }
        let Some((fd, stat)) = build.open(uid)? else {
            continue;
        };
        if matches!(stat.state, b'T' | b't') {
            continue;
        }
        // Persist intent first so a timer or host interruption cannot strand a stopped task.
        paused.tasks.push(build);
        save(&paused)?;
        match signal(&fd, libc::SIGSTOP) {
            Ok(true) => {
                eprintln!(
                    "disk pressure: paused build task {} on device {}",
                    build.pid, build.device
                );
            }
            result => {
                paused.tasks.pop();
                save(&paused)?;
                result?;
            }
        }
    }
    Ok(())
}

/// Reconcile one recorded pause and report whether its identity still belongs in the journal.
fn keep_paused<T>(
    current: io::Result<Option<(T, ProcStat)>>,
    held: bool,
    signal: impl FnOnce(&T, libc::c_int) -> io::Result<bool>,
) -> io::Result<bool> {
    let Some((handle, stat)) = current? else {
        return Ok(false);
    };
    if held {
        return if matches!(stat.state, b'T' | b't') {
            Ok(true)
        } else {
            signal(&handle, libc::SIGSTOP)
        };
    }
    // SIGCONT also cancels a SIGSTOP that is pending while the task is in disk sleep.
    signal(&handle, libc::SIGCONT)?;
    Ok(false)
}

impl Task {
    /// Use the boot-local start time to distinguish a previously recorded PID from its reuse.
    fn identity(&self) -> (u32, u64) {
        (self.pid, self.started)
    }

    /// Open a PID descriptor and check the boot-local start time and owner before signaling.
    fn open(&self, uid: u32) -> io::Result<Option<(OwnedFd, ProcStat)>> {
        // SAFETY: pidfd_open takes a numeric PID and zero flags, returning an owned descriptor.
        let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, self.pid, 0) };
        if raw < 0 {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::ESRCH) => Ok(None),
                _ => Err(error),
            };
        }
        // SAFETY: the successful syscall returned a new descriptor owned by this caller.
        let fd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
        let path = proc_path(self.pid);
        Ok(owned_task(&path, uid)?
            .filter(|stat| stat.started == self.started)
            .map(|stat| (fd, stat)))
    }
}

/// Return whether the signal reached the same still-live task.
fn signal(fd: &OwnedFd, signal: libc::c_int) -> io::Result<bool> {
    // SAFETY: fd owns a PID descriptor, and null siginfo selects standard signal delivery.
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if result == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(false),
        _ => Err(error),
    }
}

/// Check ownership before reading proc state or considering a task as a signal target.
pub(super) fn owned_task(path: &Path, uid: u32) -> io::Result<Option<ProcStat>> {
    match fs::metadata(path) {
        Ok(meta) if meta.uid() == uid => process_stat(path),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Return the canonical proc directory for a sampled numeric PID.
fn proc_path(pid: u32) -> PathBuf {
    Path::new("/proc").join(pid.to_string())
}

/// Follow sampler ancestry before selecting builds, including ancestors owned by another UID.
fn sampler_ancestry() -> io::Result<BTreeSet<u32>> {
    let mut ancestry = BTreeSet::new();
    let mut pid = std::process::id();
    while pid != 0 && ancestry.insert(pid) {
        let Some(stat) = process_stat(&proc_path(pid))? else {
            break;
        };
        pid = stat.parent;
    }
    Ok(ancestry)
}

/// Find new descendants of recorded tasks, then one new Cargo build per held device.
fn youngest_builds(
    held: &BTreeSet<u64>,
    roots: &[PathBuf],
    recorded: &[Task],
    ancestry: &BTreeSet<u32>,
    uid: u32,
    end: Instant,
) -> io::Result<Vec<Task>> {
    let recorded: BTreeMap<_, _> = recorded
        .iter()
        .filter(|task| held.contains(&task.device))
        .map(|task| (task.identity(), *task))
        .collect();
    let mut held_tasks = Vec::new();
    let mut youngest = BTreeMap::<u64, Task>::new();
    let mut children = BTreeMap::<u32, Vec<Task>>::new();
    for entry in fs::read_dir("/proc")? {
        if Instant::now() >= end {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "build process sample expired",
            ));
        }
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        if ancestry.contains(&pid) {
            continue;
        }
        let path = entry.path();
        let Some(stat) = owned_task(&path, uid).ok().flatten() else {
            continue;
        };
        let mut task = Task {
            pid,
            started: stat.started,
            device: 0,
        };
        children.entry(stat.parent).or_default().push(task);
        if let Some(recorded) = recorded.get(&task.identity()) {
            held_tasks.push(*recorded);
            continue;
        }
        if matches!(stat.state, b'T' | b't')
            || fs::read_link(path.join("exe"))
                .ok()
                .as_deref()
                .and_then(Path::file_name)
                != Some(OsStr::new("cargo"))
        {
            continue;
        }
        let Ok(target) = cargo_path(&path) else {
            continue;
        };
        if !roots.iter().any(|root| target.starts_with(root)) {
            continue;
        }
        let Some(device) = target
            .ancestors()
            .find_map(|path| path.metadata().ok().map(|meta| meta.dev()))
            .filter(|device| held.contains(device))
        else {
            continue;
        };
        task.device = device;
        if youngest
            .get(&device)
            .is_none_or(|best| (best.started, best.pid) < (task.started, task.pid))
        {
            youngest.insert(device, task);
        }
    }
    let mut tasks = Vec::new();
    let mut seen = BTreeSet::new();
    for root in held_tasks.into_iter().chain(youngest.into_values()) {
        let mut pending = vec![root];
        while let Some(task) = pending.pop() {
            if !seen.insert(task.pid) {
                continue;
            }
            if !recorded.contains_key(&task.identity()) {
                tasks.push(task);
            }
            if let Some(rows) = children.get(&task.pid) {
                pending.extend(
                    rows.iter()
                        .filter(|child| child.started >= task.started)
                        .map(|child| Task {
                            device: task.device,
                            ..*child
                        }),
                );
            }
        }
    }
    Ok(tasks)
}

/// Read Cargo's explicit target from either spelling of the argument.
pub(crate) fn explicit_cargo_target(command: &[u8]) -> Option<&[u8]> {
    let mut words = command.split(|&byte| byte == 0).skip(1);
    while let Some(word) = words.next() {
        if word == b"--" {
            break;
        }
        let target = if word == b"--target-dir" {
            words.next()
        } else {
            word.strip_prefix(b"--target-dir=")
        };
        if let Some(target) = target.filter(|target| !target.is_empty()) {
            return Some(target);
        }
    }
    None
}

/// Resolve Cargo's explicit destination in its process namespace before using the cwd device.
fn cargo_path(pid: &Path) -> io::Result<PathBuf> {
    let command = fs::read(pid.join("cmdline"))?;
    if let Some(target) = explicit_cargo_target(&command) {
        return process_cargo_path(pid, Path::new(OsStr::from_bytes(target)));
    }
    let env = fs::read(pid.join("environ"))?;
    for key in [b"CARGO_TARGET_DIR=".as_slice(), b"CARGO_BUILD_TARGET_DIR="] {
        if let Some(target) = env
            .split(|&byte| byte == 0)
            .filter_map(|field| field.strip_prefix(key))
            .find(|value| !value.is_empty())
        {
            return process_cargo_path(pid, Path::new(OsStr::from_bytes(target)));
        }
    }
    fs::canonicalize(pid.join("cwd"))
}
