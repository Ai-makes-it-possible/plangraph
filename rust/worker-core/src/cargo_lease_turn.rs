//! First come, first served order among the waiters of one Cargo lease, kept by the kernel.
//!
//! A waiter that found the lease busy takes a blocking lock on a second file next to the lease
//! file. The kernel grants that lock to waiters in the order they asked, releases it when the
//! owner exits, and the file is one inode however the path is spelled. Only the owner of the
//! turn retries the lease, so a shared request is never held back by a waiter that is not
//! queued yet: the first try is always made without a turn.
use std::{path::Path, time::Duration};

#[cfg(unix)]
use std::{
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
    path::PathBuf,
    sync::mpsc,
};

/// The place of one waiter in the line of a target.
pub struct Turn {
    #[cfg(unix)]
    state: State,
}

#[cfg(unix)]
enum State {
    /// The lock is still being waited for by a helper thread.
    Queued(mpsc::Receiver<File>),
    /// This waiter owns the turn until it is dropped.
    Mine(File),
    /// The line could not be kept: every waiter just retries.
    Unordered,
}

#[cfg(unix)]
fn line_file(target: &Path) -> Option<PathBuf> {
    let parent = target.parent()?;
    std::fs::create_dir_all(parent).ok()?;
    let mut name = target.file_name()?.to_os_string();
    name.push(".line.plangraph-lock");
    Some(std::fs::canonicalize(parent).ok()?.join(name))
}

#[cfg(unix)]
fn unlock(file: &File) {
    // SAFETY: the descriptor is owned by `file`; flock retains no pointers.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
}

impl Turn {
    /// Join the line for `target`; the turn comes when every earlier waiter has left.
    #[cfg(unix)]
    pub fn join(target: &Path) -> Self {
        Self {
            state: Self::queue(target).map_or(State::Unordered, State::Queued),
        }
    }

    #[cfg(unix)]
    fn queue(target: &Path) -> Option<mpsc::Receiver<File>> {
        let path = line_file(target)?;
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&path)
            .or_else(|_| File::open(&path))
            .ok()?;
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("cargo-lease-turn".into())
            .spawn(move || {
                let fd = file.as_raw_fd();
                loop {
                    // SAFETY: `file` owns the descriptor for the whole wait.
                    if unsafe { libc::flock(fd, libc::LOCK_EX) } == 0 {
                        break;
                    }
                    if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                        return;
                    }
                }
                // A waiter that left in the meantime hands the turn on at once.
                if let Err(mpsc::SendError(file)) = send.send(file) {
                    unlock(&file);
                }
            })
            .ok()?;
        Some(receive)
    }

    /// On a host that cannot keep the line every waiter retries at once.
    #[cfg(not(unix))]
    pub fn join(_: &Path) -> Self {
        Self {}
    }

    /// Wait at most `slice` for the turn. True when the waiter may try the lease now: then the
    /// call took the whole slice, so a caller that retries in a loop does not spin.
    pub fn wait(&mut self, slice: Duration) -> bool {
        #[cfg(unix)]
        match &self.state {
            State::Queued(line) => match line.recv_timeout(slice) {
                Ok(file) => {
                    self.state = State::Mine(file);
                    return true;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return false,
                Err(mpsc::RecvTimeoutError::Disconnected) => self.state = State::Unordered,
            },
            State::Mine(_) | State::Unordered => (),
        }
        std::thread::sleep(slice);
        true
    }
}

#[cfg(unix)]
impl Drop for Turn {
    fn drop(&mut self) {
        // Closing alone leaves the lock held if a forked child inherited the descriptor.
        if let State::Mine(file) = &self.state {
            unlock(file);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const SLICE: Duration = Duration::from_millis(50);

    fn target(root: &Path) -> std::path::PathBuf {
        root.join("cargo-target")
    }

    /// The kernel serves the waiters in the order they asked, round after round.
    #[test]
    fn waiters_get_their_turn_in_the_order_they_joined() {
        let root = tempfile::tempdir().unwrap();
        let target = target(root.path());
        for round in 0..8 {
            let first = Turn::join(&target);
            let order = Mutex::new(Vec::new());
            std::thread::scope(|scope| {
                for name in 0..5 {
                    let (target, order) = (&target, &order);
                    scope.spawn(move || {
                        let mut turn = Turn::join(target);
                        while !turn.wait(SLICE) {}
                        order.lock().unwrap().push(name);
                        std::thread::sleep(Duration::from_millis(20));
                    });
                    std::thread::sleep(Duration::from_millis(60));
                }
                drop(first);
            });
            assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3, 4], "round {round}");
        }
    }

    /// One inode keeps one line, whichever way the parent folder is spelled.
    #[test]
    fn a_link_to_the_folder_joins_the_same_line() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, root.path().join("link")).unwrap();
        let mut first = Turn::join(&real.join("cargo-target"));
        assert!(first.wait(SLICE));
        let mut second = Turn::join(&root.path().join("link").join("cargo-target"));
        assert!(!second.wait(Duration::from_millis(200)));
        drop(first);
        assert!(second.wait(Duration::from_secs(5)));
    }

    /// A waiter that gave up hands its place on as soon as it would have come.
    #[test]
    fn a_waiter_that_left_does_not_hold_the_line() {
        let root = tempfile::tempdir().unwrap();
        let target = target(root.path());
        let mut first = Turn::join(&target);
        assert!(first.wait(SLICE));
        let gone = Turn::join(&target);
        let mut last = Turn::join(&target);
        drop(gone);
        assert!(!last.wait(Duration::from_millis(200)));
        drop(first);
        assert!(last.wait(Duration::from_secs(5)));
    }
}
