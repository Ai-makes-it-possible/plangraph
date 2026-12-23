//! Linux process inventory, activation locks and pidfd signalling.
use super::{
    ownership::{self, Run},
    processes::{self, Snapshot},
};
use crate::{
    cleanup_policy, lockfile, reap_run_dirs,
    run::{
        group_member::{Member, PinnedMember},
        record,
    },
};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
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
    /// Remove one leftover probe folder and journal it.
    fn remove_folder(&self, folder: &Path) -> io::Result<()>;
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

    /// Refuse a link, a mount inside or a working process; the protected project check runs in
    /// the journal.
    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        // Read every working folder again: this also sees a sandboxed process, whose other
        // facts the inventory does not collect.
        if fs::read_dir("/proc")?.flatten().any(|process| {
            fs::read_link(process.path().join("cwd")).is_ok_and(|cwd| cwd.starts_with(folder))
        }) {
            return Err(io::Error::other("a process works in the folder"));
        }
        crate::reap_journal::directory(folder)?;
        crate::reap_journal::check_mounts(folder)?;
        cleanup_policy::remove(folder, None, Some(&self.state), "leg-probe-folder", || {
            fs::remove_dir_all(folder)
        })
    }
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
