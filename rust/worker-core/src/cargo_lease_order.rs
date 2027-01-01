//! First come, first served among the processes that wait for one Cargo target lease.
//!
//! A waiter puts a ticket named by its arrival time and process id in a folder of /tmp named by the lock file and only tries the lease while no live ticket is older than its own. A ticket
//! of a dead process is dropped by the next reader; the waiter removes its own when it is done.
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// The place of one waiter in the line for a target.
pub struct Ticket {
    dir: PathBuf,
    name: String,
}

impl Ticket {
    /// Join the line of `target`; `None` when the line cannot be kept, and the wait is then unordered.
    pub fn take(target: &Path) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt;
        let lock = crate::cargo_cache::lease_lock_path(target).ok()?;
        // FNV-1a keeps the folder name the same for every program version.
        let name = lock
            .as_os_str()
            .as_bytes()
            .iter()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
            });
        // Outside the checkout and the build folder, so a waiting line never dirties either.
        let dir = PathBuf::from("/tmp")
            .join("plangraph-cargo-lease-line")
            .join(format!("{name:016x}"));
        Self::take_in(&dir)
    }

    fn take_in(dir: &Path) -> Option<Self> {
        fs::create_dir_all(dir).ok()?;
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_micros();
        let name = format!("{at:020}-{}", std::process::id());
        fs::write(dir.join(&name), b"").ok()?;
        Some(Self {
            dir: dir.to_owned(),
            name,
        })
    }

    /// The live tickets older than this one, oldest first; dead ones are removed on the way.
    fn ahead(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut older: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| *name < self.name)
            .filter(|name| {
                let alive = alive(name);
                if !alive {
                    let _ = fs::remove_file(self.dir.join(name));
                }
                alive
            })
            .collect();
        older.sort();
        older
    }

    /// Whether no live waiter arrived before this one.
    pub fn first(&self) -> bool {
        self.ahead().is_empty()
    }

    /// How many live waiters stand before this one.
    pub fn waiting_ahead(&self) -> usize {
        self.ahead().len()
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.dir.join(&self.name));
    }
}

fn alive(ticket: &str) -> bool {
    let Some(pid) = ticket
        .rsplit('-')
        .next()
        .and_then(|pid| pid.parse::<i32>().ok())
    else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid, 0) };
    found == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_older_live_ticket_goes_first_and_a_dead_one_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let line = dir.path().join("line");
        let first = Ticket::take_in(&line).unwrap();
        let second = Ticket::take_in(&line).unwrap();
        assert!(first.first() && !second.first());
        assert_eq!(second.waiting_ahead(), 1);
        fs::write(line.join(format!("{:020}-{}", 1, i32::MAX)), b"").unwrap();
        assert!(first.first(), "a dead ticket never holds the line");
        drop(first);
        assert!(second.first());
        assert!(fs::read_dir(&line).unwrap().count() == 1);
    }
}
