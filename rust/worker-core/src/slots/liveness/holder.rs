//! The ticket file of one queue or slot row: `<state>/runs/<run_id>/holder.json`.
//!
//! It names the process that queued the row and the process id namespace that process id belongs
//! to, and that holder keeps an exclusive lock on it while it lives. The ticket files of one
//! holder may be links to one locked file, so that its queue costs one descriptor. A lock is seen across
//! process id namespaces and a process id is not: a caller in a sandbox learns from the lock
//! whether a holder outside still lives, and the other way round. A record left locked by a
//! holder that released nothing reads as dead; a released record says so, and its process id is
//! judged only inside its own namespace. A row that moved on to a process the holder started
//! keeps the file as it is: that process id is of the same namespace, so it is judged there and
//! is unknown elsewhere. Only Linux has such namespaces; elsewhere nothing is written.

use std::{io, path::Path};

#[cfg(target_os = "linux")]
pub(super) use linux::{foreign, state};

/// Held by the process that queued a row. Dropping it without [`HolderLock::release`] leaves the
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
    /// Publish the same locked file as the ticket file of another run of this holder.
    pub(crate) fn share(&self, state_dir: &Path, run_id: &str) -> io::Result<HolderLock> {
        #[cfg(target_os = "linux")]
        return Ok(HolderLock {
            held: self.held.share(state_dir, run_id)?,
        });
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (state_dir, run_id);
            Ok(HolderLock {})
        }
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
        sync::Arc,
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
        lock: Arc<lockfile::LockGuard>,
    }

    fn record(pid: u32, start_time: u64, locked: bool) -> Record {
        Record {
            pid,
            start_time,
            pid_ns: pid_namespace(),
            locked,
        }
    }

    /// Two namespaces that could not be read are not known to be the same one.
    fn same_namespace(record: &Record) -> bool {
        record.pid_ns.is_some() && record.pid_ns == pid_namespace()
    }

    fn path(state_dir: &Path, run_id: &str) -> io::Result<PathBuf> {
        Ok(run_dir(state_dir, run_id)
            .map_err(io::Error::other)?
            .join(FILE))
    }

    /// The ticket path of `run_id`, in a directory that exists, and a free name beside it.
    fn staging(state_dir: &Path, run_id: &str) -> io::Result<(PathBuf, PathBuf)> {
        let path = path(state_dir, run_id)?;
        fs::create_dir_all(parent(&path))?;
        let temp = path.with_extension(format!("{:016x}.tmp", rand::random::<u64>()));
        Ok((path, temp))
    }

    fn parent(path: &Path) -> &Path {
        path.parent()
            .expect("a ticket file lies in a run directory")
    }

    /// Rename a staged ticket file into place and put the new name on disk before any row
    /// refers to it.
    fn publish(temp: &Path, path: &Path) -> io::Result<()> {
        fs::rename(temp, path)?;
        File::open(parent(path))?.sync_all()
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
        let (path, temp) = staging(state_dir, run_id)?;
        let lock = lockfile::try_lock(&temp)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("a new ticket file is already locked"))?;
        let record = record(pid, start_time, true);
        let published = fs::write(
            &temp,
            serde_json::to_vec(&record).map_err(io::Error::other)?,
        )
        // On disk before any row refers to it: an empty file after a power loss reads unknown.
        .and_then(|()| File::open(&temp)?.sync_all())
        .and_then(|()| publish(&temp, &path));
        if let Err(error) = published {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        Ok(Held {
            path,
            record,
            lock: Arc::new(lock),
        })
    }

    impl Held {
        /// Link the locked file under the ticket name of `run_id`.
        pub(super) fn share(&self, state_dir: &Path, run_id: &str) -> io::Result<Held> {
            let (path, temp) = staging(state_dir, run_id)?;
            let published = fs::hard_link(&self.path, &temp).and_then(|()| publish(&temp, &path));
            // A rename onto another link of the same file moves nothing and keeps both names.
            let _ = fs::remove_file(&temp);
            published?;
            Ok(Held {
                path,
                record: self.record,
                lock: self.lock.clone(),
            })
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

    /// The ticket record of `run_id` and the descriptor it was read from; `None` where there is
    /// none, as for a row of an older version.
    fn lookup(state_dir: &Path, run_id: &str) -> io::Result<Option<(File, Record)>> {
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
        Ok(Some((file, record)))
    }

    /// What the ticket file proves about the holder; `None` leaves it to the process id.
    pub(in super::super) fn state(
        state_dir: &Path,
        run_id: &str,
        pid: u32,
        start_time: u64,
    ) -> Option<ProcessState> {
        match lookup(state_dir, run_id) {
            Ok(Some((file, record)))
                if record.locked && (record.pid, record.start_time) == (pid, start_time) =>
            {
                Some(match lockfile::held_exclusively(&file) {
                    Ok(true) => ProcessState::Alive,
                    Ok(false) => ProcessState::Dead,
                    Err(_) => ProcessState::Unknown,
                })
            }
            Ok(Some((_, record))) => (!same_namespace(&record)).then_some(ProcessState::Unknown),
            Ok(None) => None,
            Err(_) => Some(ProcessState::Unknown),
        }
    }

    /// Whether the row was written in another process id namespace than the caller's.
    pub(in super::super) fn foreign(state_dir: &Path, run_id: &str) -> bool {
        match lookup(state_dir, run_id) {
            Ok(found) => found.is_some_and(|(_, record)| !same_namespace(&record)),
            Err(_) => true,
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::slots::{pid_namespace, GroupLiveness, LinuxLiveness, ProcessState};

    /// A row moved on from the holder to a process it started is judged by that process id
    /// inside the holder's namespace and is unknown outside it.
    #[test]
    fn a_row_that_moved_on_is_judged_in_the_namespace_of_its_holder() {
        let state = tempfile::tempdir().unwrap();
        let proc_root = tempfile::tempdir().unwrap();
        let probe =
            LinuxLiveness::new(proc_root.path(), proc_root.path()).with_tickets(state.path());
        let _lock = hold_ticket(state.path(), "run-a", 7, 1).unwrap();
        assert_eq!(probe.holder_state("run-a", 7, 1), ProcessState::Alive);
        assert_eq!(probe.holder_state("run-a", 8, 1), ProcessState::Dead);
        assert!(!probe.foreign("run-a", 8, 1));

        let other = pid_namespace().unwrap() + 1;
        std::fs::write(
            state.path().join("runs/run-a/holder.json"),
            format!(r#"{{"pid":7,"start_time":1,"pid_ns":{other},"locked":true}}"#),
        )
        .unwrap();
        assert_eq!(probe.holder_state("run-a", 8, 1), ProcessState::Unknown);
        assert!(probe.foreign("run-a", 8, 1));
    }
}
