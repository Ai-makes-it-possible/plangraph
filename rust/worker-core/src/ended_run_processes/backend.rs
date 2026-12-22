//! Linux process inventory, activation locks and pidfd signalling.
use super::{
    ownership::{self, Run},
    processes::{self, Snapshot},
};
use crate::{
    lockfile, reap_run_dirs,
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
        let control = directory.join("writer-control.lock");
        let supervisor = directory.join("writer-supervisor.lock");
        let before = (lock_identity(&control)?, lock_identity(&supervisor)?);
        let locks = reap_run_dirs::lock_writer(&directory)?;
        if locks.len() < 2 || before != (lock_identity(&control)?, lock_identity(&supervisor)?) {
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
}

/// Recheck that both transition lock paths still refer to the original files.
fn lock_identity(path: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_file() {
        Ok((meta.dev(), meta.ino()))
    } else {
        Err(io::Error::other("writer transition lock unavailable"))
    }
}
