//! Linux process inventory, activation locks and pidfd signalling.
use super::{
    check_time,
    ownership::{self, Run},
    probes::ProbeFolder,
    processes::{self, Snapshot},
};
use crate::{
    cleanup_policy, disk_hygiene, disk_runtime, lockfile, reap_run_dirs,
    run::{
        group_member::{Member, PinnedMember},
        record,
    },
};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub(super) trait Backend {
    type Pin;
    type Locks;

    /// Read the current process relationships and identities.
    fn snapshot(&self, end: Instant) -> io::Result<Snapshot>;
    /// Read current run activation and writer status.
    fn runs(&self, end: Instant) -> io::Result<Vec<Run>>;
    /// Exclude a concurrent writer transition while the guard lives.
    fn lock_run(&self, id: &str) -> io::Result<Self::Locks>;
    /// Pin the selected identity before the final authority readback.
    fn pin(&self, member: Member) -> io::Result<Self::Pin>;
    /// Signal the pinned identity.
    fn send(&self, pin: &Self::Pin, signal: i32) -> io::Result<()>;
    /// Confirm exit for that specific pinned identity.
    fn exited(&self, pin: &Self::Pin) -> io::Result<bool>;
    /// Yield for at most the remaining grace time.
    fn pause(&self, time: Duration);
    /// Say why one leftover probe folder may not be removed, without touching it.
    fn check_folder(&self, folder: &ProbeFolder, end: Instant) -> io::Result<()>;
    /// Remove one leftover probe folder and journal it.
    fn remove_folder(&self, folder: &ProbeFolder, end: Instant) -> io::Result<()>;
}

pub(super) struct Linux {
    pub(super) state: PathBuf,
    pub(super) host: String,
}

impl Backend for Linux {
    type Pin = PinnedMember;
    type Locks = Vec<lockfile::LockGuard>;

    /// Collect the complete local process table.
    fn snapshot(&self, end: Instant) -> io::Result<Snapshot> {
        processes::inventory(end)
    }

    /// Load records from the local spawner state.
    fn runs(&self, end: Instant) -> io::Result<Vec<Run>> {
        ownership::runs(&self.state, &self.host, end)
    }

    /// Hold the activation's transition locks through final readback and signalling.
    fn lock_run(&self, id: &str) -> io::Result<Self::Locks> {
        let directory = record::run_dir(&self.state, id).map_err(io::Error::other)?;
        crate::reap_journal::directory(&directory)?;
        let control = directory.join("writer-control.lock");
        let supervisor = directory.join("writer-supervisor.lock");
        // Launch and resume both take the supervisor lock. The control lock
        // is created lazily for checkout mutations and may never have existed.
        let supervisor_id = lock_identity(&supervisor)?
            .ok_or_else(|| io::Error::other("writer supervisor lock unavailable"))?;
        let control_id = lock_identity(&control)?;
        let locks = reap_run_dirs::lock_writer(&directory)?;
        let holds = |identity| locks.iter().any(|lock| lock.holds_identity(identity));
        if lock_identity(&supervisor)? != Some(supervisor_id)
            || lock_identity(&control)? != control_id
            || !holds(supervisor_id)
            || control_id.is_some_and(|identity| !holds(identity))
        {
            return Err(io::Error::other("writer transition locks changed"));
        }
        Ok(locks)
    }

    /// Open a pidfd before rechecking authority against fresh evidence.
    fn pin(&self, member: Member) -> io::Result<Self::Pin> {
        PinnedMember::open(member)
    }

    /// Signal only the pinned identity.
    fn send(&self, pin: &Self::Pin, signal: i32) -> io::Result<()> {
        pin.send(signal)
    }

    /// Query exit state through the pinned identity.
    fn exited(&self, pin: &Self::Pin) -> io::Result<bool> {
        pin.exited()
    }

    /// Yield during the shared grace window.
    fn pause(&self, time: Duration) {
        thread::sleep(time);
    }

    /// Refuse a folder that a process still references, that holds a mount or a protected
    /// project, or that is no longer the one listed. Report and removal ask the same.
    fn check_folder(&self, folder: &ProbeFolder, end: Instant) -> io::Result<()> {
        let path = &folder.path;
        // Working folders, executables, open and mapped files, also of sandboxed processes.
        let references = disk_runtime::hygiene_references(end)?;
        if references
            .cwds
            .iter()
            .chain(&references.open_paths)
            .any(|used| Path::new(OsStr::from_bytes(used)).starts_with(path))
        {
            return Err(io::Error::other("a process uses the folder"));
        }
        crate::reap_journal::directory(path)?;
        crate::reap_journal::check_mounts(path)?;
        let policy = cleanup_policy::Policy::load()?;
        policy.check(path, None)?;
        reject_protected(path, &policy, end)?;
        if !folder.unchanged(end) {
            return Err(io::Error::other("the folder changed since it was listed"));
        }
        Ok(())
    }

    /// Run every refusal again, then journal and remove.
    fn remove_folder(&self, folder: &ProbeFolder, end: Instant) -> io::Result<()> {
        self.check_folder(folder, end)?;
        let path = &folder.path;
        cleanup_policy::remove(path, None, Some(&self.state), "leg-probe-folder", || {
            fs::remove_dir_all(path)
        })
    }
}

/// Refuse a tree that holds a protected project or a checkout of one at any depth.
fn reject_protected(
    directory: &Path,
    policy: &cleanup_policy::Policy,
    end: Instant,
) -> io::Result<()> {
    // A bare repository has no `.git` entry and may carry any name; its origin names it.
    if directory.file_name() != Some(OsStr::new(".git"))
        && directory.join("HEAD").is_file()
        && directory.join("objects").is_dir()
        && directory.join("refs").is_dir()
        && policy.protects_repo(directory)?
    {
        return Err(cleanup_policy::protected());
    }
    for entry in fs::read_dir(directory)? {
        check_time(end)?;
        let entry = entry?;
        let path = entry.path();
        if policy.protects_path(&path)
            || disk_hygiene::reserved_component(&path)
            || (entry.file_name() == ".git" && policy.protects_repo(directory)?)
        {
            return Err(cleanup_policy::protected());
        }
        if entry.file_type()?.is_dir() {
            reject_protected(&path, policy, end)?;
        }
    }
    Ok(())
}

/// Distinguish a lazy lock that has never existed from an unsafe or unreadable anchor.
fn lock_identity(path: &Path) -> io::Result<Option<(u64, u64)>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some((meta.dev(), meta.ino()))),
        Ok(_) => Err(io::Error::other("writer transition lock unavailable")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
