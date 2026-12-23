//! The ticket file of one queue or slot row: `<state>/runs/<run_id>/holder.json`.
//!
//! It names the process the row is keyed to and the process id namespace that process id belongs
//! to, and the holder of the row keeps an exclusive lock on it while it lives. A lock is seen
//! across process id namespaces and a process id is not: a caller in a sandbox learns from the
//! lock whether a holder outside still lives, and the other way round. A record left locked by a
//! holder that released nothing reads as dead; a released or handed-over record says so, and its
//! process id is judged only inside its own namespace. Only Linux has such namespaces; elsewhere
//! nothing is written.

use std::{io, path::Path};

#[cfg(target_os = "linux")]
pub(super) use linux::{foreign, state};

/// Held by the process a row is keyed to. Dropping it without [`HolderLock::release`] leaves the
/// record saying that a holder keeps the lock, which then reads as a holder that died.
#[derive(Debug)]
pub struct HolderLock {
    #[cfg(target_os = "linux")]
    held: linux::Held,
}

/// Write and lock the ticket file of `run_id` for the row keyed `(pid, start_time)`; the caller
/// does this before the row becomes visible.
pub fn hold_ticket(
    state_dir: &Path,
    run_id: &str,
    pid: u32,
    start_time: u64,
) -> io::Result<HolderLock> {
    #[cfg(target_os = "linux")]
    return Ok(HolderLock {
        held: linux::hold(state_dir, run_id, pid, start_time)?,
    });
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (state_dir, run_id, pid, start_time);
        Ok(HolderLock {})
    }
}

impl HolderLock {
    /// Name the process the row is keyed to from now on. It keeps no lock, so its process id is
    /// the evidence again, inside the namespace of the caller.
    pub fn hand_over(&mut self, pid: u32, start_time: u64) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        self.held.hand_over(pid, start_time)?;
        #[cfg(not(target_os = "linux"))]
        let _ = (pid, start_time);
        Ok(())
    }

    /// The row left the table while its holder lives on: the free lock must not read as death.
    pub fn release(self) {
        #[cfg(target_os = "linux")]
        self.held.release();
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::super::{pid_namespace, ProcessState};
    use crate::{
        lockfile,
        run::{record::run_dir, record_io::atomic_write_private},
    };
    use serde::{Deserialize, Serialize};
    use std::{
        fs::{self, File, OpenOptions},
        io::{self, Read},
        os::unix::fs::OpenOptionsExt,
        path::{Path, PathBuf},
    };

    const FILE: &str = "holder.json";

    #[derive(Debug, Clone, Copy, Serialize, Deserialize)]
    struct Record {
        pid: u32,
        start_time: u64,
        pid_ns: Option<u64>,
        /// The process that wrote the record keeps the file locked while it lives.
        locked: bool,
    }

    #[derive(Debug)]
    pub(super) struct Held {
        path: PathBuf,
        record: Record,
        _lock: lockfile::LockGuard,
    }

    fn record(pid: u32, start_time: u64, locked: bool) -> Record {
        Record {
            pid,
            start_time,
            pid_ns: pid_namespace(),
            locked,
        }
    }

    fn path(state_dir: &Path, run_id: &str) -> io::Result<PathBuf> {
        Ok(run_dir(state_dir, run_id)
            .map_err(io::Error::other)?
            .join(FILE))
    }

    fn write(path: &Path, record: &Record) -> io::Result<()> {
        atomic_write_private(path, &serde_json::to_vec(record).map_err(io::Error::other)?)
    }

    /// Lock a new file first and rename it into place, so no reader sees it written but unheld.
    pub(super) fn hold(
        state_dir: &Path,
        run_id: &str,
        pid: u32,
        start_time: u64,
    ) -> io::Result<Held> {
        let path = path(state_dir, run_id)?;
        fs::create_dir_all(
            path.parent()
                .expect("a ticket file lies in a run directory"),
        )?;
        let temp = path.with_extension(format!("{:016x}.tmp", rand::random::<u64>()));
        let lock = lockfile::try_lock(&temp)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("a new ticket file is already locked"))?;
        let record = record(pid, start_time, true);
        let published = fs::write(
            &temp,
            serde_json::to_vec(&record).map_err(io::Error::other)?,
        )
        .and_then(|()| fs::rename(&temp, &path));
        if let Err(error) = published {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        Ok(Held {
            path,
            record,
            _lock: lock,
        })
    }

    impl Held {
        pub(super) fn hand_over(&mut self, pid: u32, start_time: u64) -> io::Result<()> {
            let next = record(pid, start_time, false);
            write(&self.path, &next)?;
            self.record = next;
            Ok(())
        }

        pub(super) fn release(self) {
            if self.record.locked {
                let released = Record {
                    locked: false,
                    ..self.record
                };
                if let Err(error) = write(&self.path, &released) {
                    eprintln!("slot ticket release not recorded: {error}");
                }
            }
        }
    }

    /// The record of the row keyed `(pid, start_time)` and the descriptor it was read from.
    /// `None` when no record names that row: a row of an older version, or of another holder.
    fn lookup(
        state_dir: &Path,
        run_id: &str,
        pid: u32,
        start_time: u64,
    ) -> io::Result<Option<(File, Record)>> {
        // A run id that names no run directory has no ticket file.
        let Ok(path) = path(state_dir, run_id) else {
            return Ok(None);
        };
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut text = String::new();
        (&file).take(4096).read_to_string(&mut text)?;
        let record: Record = serde_json::from_str(&text).map_err(io::Error::other)?;
        Ok((record.pid == pid && record.start_time == start_time).then_some((file, record)))
    }

    /// What the ticket file proves about the holder; `None` leaves it to the process id.
    pub(in super::super) fn state(
        state_dir: &Path,
        run_id: &str,
        pid: u32,
        start_time: u64,
    ) -> Option<ProcessState> {
        match lookup(state_dir, run_id, pid, start_time) {
            Ok(Some((file, record))) if record.locked => {
                Some(match lockfile::held_exclusively(&file) {
                    Ok(true) => ProcessState::Alive,
                    Ok(false) => ProcessState::Dead,
                    Err(_) => ProcessState::Unknown,
                })
            }
            Ok(Some((_, record))) => {
                (record.pid_ns != pid_namespace()).then_some(ProcessState::Unknown)
            }
            Ok(None) => None,
            Err(_) => Some(ProcessState::Unknown),
        }
    }

    /// Whether the row was written in another process id namespace than the caller's.
    pub(in super::super) fn foreign(
        state_dir: &Path,
        run_id: &str,
        pid: u32,
        start_time: u64,
    ) -> bool {
        match lookup(state_dir, run_id, pid, start_time) {
            Ok(found) => found.is_some_and(|(_, record)| record.pid_ns != pid_namespace()),
            Err(_) => true,
        }
    }
}
