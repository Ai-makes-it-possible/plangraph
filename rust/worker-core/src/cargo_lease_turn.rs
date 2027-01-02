//! First come, first served order among the waiters of one Cargo lease, kept as tickets in a folder.
//!
//! A waiter joins by creating a ticket file in a folder next to the lease file, named by the time
//! it came (always above every ticket present), and keeps an exclusive lock on it for as long as
//! it waits. The ticket is locked before it gets its name, so a ticket that shows up is already
//! held by a live process. A waiter holds the turn once no ticket with a smaller number is still
//! locked by a live process. A ticket whose owner has gone is removed by the next waiter that
//! finds it, and dropping a `Turn` removes its ticket at once. No lock is taken on the folder, so
//! no waiter can hold another back. The folder and its tickets are opened without following links
//! and must belong to the caller; they do not share a name with any lease file.
use std::{path::Path, time::Duration};

/// Whether this host keeps the line; elsewhere every waiter retries at once.
pub const ORDERED: bool = cfg!(target_os = "linux");

/// The place of one waiter in the line of a target.
pub struct Turn {
    #[cfg(target_os = "linux")]
    ticket: Option<linux::Ticket>,
    /// The turn has come and is kept until the value is dropped.
    mine: bool,
}

impl Turn {
    /// Join the line for `target`; the place is taken before this returns.
    pub fn join(target: &Path) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            ticket: linux::Ticket::join(target),
            mine: false,
        }
    }

    /// Whether this waiter holds a place in a line; without one it retries at once.
    pub fn kept(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.ticket.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// True once every earlier waiter has left. Without a kept line every waiter is ready.
    pub fn ready(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(ticket) = &self.ticket {
            if !self.mine {
                self.mine = ticket.first();
            }
            return self.mine;
        }
        true
    }

    /// Wait at most `slice` for the turn. True when the waiter may try the lease now: a waiter
    /// that already has the turn, or keeps no line, sleeps the whole slice first, so a caller
    /// that retries in a loop does not spin.
    pub fn wait(&mut self, slice: Duration) -> bool {
        if !self.kept() {
            std::thread::sleep(slice);
            return true;
        }
        let end = std::time::Instant::now() + slice;
        if !self.mine && self.ready() {
            return true;
        }
        while !self.mine {
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            std::thread::sleep(left.min(Duration::from_millis(25)));
            if self.ready() {
                return true;
            }
        }
        std::thread::sleep(slice);
        true
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        ffi::{CString, OsStr, OsString},
        fs::File,
        io,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::{OsStrExt, OsStringExt},
        },
        path::Path,
        time::{SystemTime, UNIX_EPOCH},
    };

    /// The folder that holds every line of one parent folder.
    const FOLDER: &str = ".plangraph-cargo-line";
    const DIGITS: usize = 20;
    /// Names of the line folder are kept far below the limit of a folder entry.
    const KEY_BYTES: usize = 100;

    pub struct Ticket {
        folder: OwnedFd,
        parent: OwnedFd,
        line: CString,
        name: CString,
        /// Held for the life of the ticket: the lock on it says the waiter is alive.
        _file: File,
    }

    fn c(text: &str) -> CString {
        CString::new(text).unwrap_or_default()
    }

    fn check(code: libc::c_int) -> io::Result<libc::c_int> {
        if code < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(code)
        }
    }

    /// A name for the line of one target that fits a folder entry: the bytes in hex while short,
    /// else a prefix and a hash of the whole name.
    fn key(name: &[u8]) -> String {
        let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
        if name.len() <= KEY_BYTES / 2 {
            return hex(name);
        }
        let hash = name.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
        format!("{}-{hash:016x}", hex(&name[..KEY_BYTES / 4]))
    }

    /// Open a folder below `parent` without following a link; it is made on the first use and
    /// must belong to this user.
    fn folder(parent: &OwnedFd, name: &CString, make: bool) -> io::Result<OwnedFd> {
        // SAFETY: plain system calls on descriptors and NUL-ended names that live for the call.
        unsafe {
            if make {
                let made = libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700);
                if made < 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
                    return Err(io::Error::last_os_error());
                }
            }
            let fd = check(libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            ))?;
            let folder = OwnedFd::from_raw_fd(fd);
            owned_by_caller(&folder, libc::S_IFDIR)?;
            Ok(folder)
        }
    }

    fn owned_by_caller(fd: &OwnedFd, kind: libc::mode_t) -> io::Result<()> {
        // SAFETY: `stat` is written by the call and read only after it succeeded.
        let stat = unsafe {
            let mut stat: libc::stat = std::mem::zeroed();
            check(libc::fstat(fd.as_raw_fd(), &mut stat))?;
            stat
        };
        // SAFETY: geteuid has no arguments and cannot fail.
        if stat.st_mode & libc::S_IFMT == kind && stat.st_uid == unsafe { libc::geteuid() } {
            Ok(())
        } else {
            Err(io::Error::other("not a file of this user"))
        }
    }

    /// The names in the open folder, read through its own descriptor; `None` when the folder
    /// cannot be read, which is never taken for an empty one.
    fn names(folder: &OwnedFd) -> Option<Vec<OsString>> {
        // SAFETY: the duplicate is owned by the directory stream, which is closed before return;
        // every entry name is a NUL-ended string that lives until the next `readdir` call.
        unsafe {
            let fd = libc::fcntl(folder.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3);
            if fd < 0 {
                return None;
            }
            let dir = libc::fdopendir(fd);
            if dir.is_null() {
                libc::close(fd);
                return None;
            }
            libc::rewinddir(dir);
            let mut found = Vec::new();
            loop {
                *libc::__errno_location() = 0;
                let entry = libc::readdir(dir);
                if entry.is_null() {
                    let failed = *libc::__errno_location() != 0;
                    libc::closedir(dir);
                    return (!failed).then_some(found);
                }
                let name = std::ffi::CStr::from_ptr((*entry).d_name.as_ptr());
                found.push(OsString::from_vec(name.to_bytes().to_vec()));
            }
        }
    }

    /// The tickets in the folder: number and name.
    fn tickets(folder: &OwnedFd) -> Option<Vec<(u64, OsString)>> {
        Some(
            names(folder)?
                .into_iter()
                .filter_map(|name| {
                    let number = name.to_str()?.get(..DIGITS)?.parse().ok()?;
                    Some((number, name))
                })
                .collect(),
        )
    }

    fn unlink(folder: &OwnedFd, name: &OsStr) {
        if let Ok(name) = CString::new(name.as_bytes()) {
            // SAFETY: both arguments are valid for the call.
            unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) };
        }
    }

    fn now_nanos() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |time| time.as_nanos() as u64)
    }

    impl Ticket {
        pub fn join(target: &Path) -> Option<Self> {
            let parent = target.parent()?;
            std::fs::create_dir_all(parent).ok()?;
            let parent = std::fs::canonicalize(parent).ok()?;
            let (line, top) = (c(&key(target.file_name()?.as_bytes())), c(FOLDER));
            let parent_fd = OwnedFd::from(File::open(&parent).ok()?);
            // A line folder that another waiter removed between our steps is made again.
            for _ in 0..4 {
                let attempt = folder(&parent_fd, &top, true)
                    .and_then(|top| folder(&top, &line, true))
                    .and_then(|folder| Self::take(folder, &parent_fd, &line));
                match attempt {
                    Ok(ticket) => return Some(ticket),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(_) => return None,
                }
            }
            None
        }

        /// Create the ticket locked under a private name, then give it its place by a link that
        /// fails when the number is taken: no other waiter ever sees it unlocked.
        fn take(folder: OwnedFd, parent: &OwnedFd, line: &CString) -> io::Result<Self> {
            let held = tickets(&folder)
                .ok_or_else(|| io::Error::other("the line folder cannot be read"))?;
            let mut number = held
                .iter()
                .map(|(number, _)| *number)
                .max()
                .map_or(1, |last| last + 1)
                .max(now_nanos());
            let private = c(&format!(".new-{}-{}", std::process::id(), now_nanos()));
            // SAFETY: the name and the descriptor are valid for the call.
            let fd = check(unsafe {
                libc::openat(
                    folder.as_raw_fd(),
                    private.as_ptr(),
                    libc::O_RDWR
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_NONBLOCK
                        | libc::O_CLOEXEC,
                    0o600,
                )
            })?;
            // SAFETY: the call returned a descriptor nothing else owns.
            let file = unsafe { File::from_raw_fd(fd) };
            // SAFETY: the descriptor is owned by `file` for the call.
            let locked =
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
            let mut failure = None;
            let placed = locked
                .then(|| {
                    (0..1000).find_map(|_| {
                        let name = c(&format!("{number:0DIGITS$}-{}", std::process::id()));
                        // SAFETY: both names and the descriptor are valid for the call.
                        let linked = unsafe {
                            libc::linkat(
                                folder.as_raw_fd(),
                                private.as_ptr(),
                                folder.as_raw_fd(),
                                name.as_ptr(),
                                0,
                            )
                        };
                        if linked == 0 {
                            return Some(name);
                        }
                        let error = io::Error::last_os_error();
                        if error.kind() == io::ErrorKind::AlreadyExists {
                            number += 1;
                            return None;
                        }
                        failure = Some(error);
                        Some(c(""))
                    })
                })
                .flatten();
            unlink(&folder, OsStr::from_bytes(private.to_bytes()));
            if let Some(error) = failure {
                return Err(error);
            }
            let name = placed
                .filter(|name| !name.as_bytes().is_empty())
                .ok_or_else(|| io::Error::other("a ticket could not be placed"))?;
            Ok(Self {
                folder,
                parent: OwnedFd::try_clone(parent)?,
                line: line.clone(),
                name,
                _file: file,
            })
        }

        /// True when no earlier ticket belongs to a live waiter; dead ones are removed. A folder
        /// that cannot be read means not yet.
        pub fn first(&self) -> bool {
            let Some(held) = tickets(&self.folder) else {
                return false;
            };
            for (_, name) in held {
                // Tickets are ordered by number, then by name, so two that share a number are
                // never both first.
                if name.as_bytes() >= self.name.to_bytes() {
                    continue;
                }
                if alive(&self.folder, &name) {
                    return false;
                }
                unlink(&self.folder, &name);
            }
            true
        }
    }

    /// A ticket counts as alive while some process holds its lock; one that is no regular file
    /// of this user, or cannot be opened, never holds the line back.
    fn alive(folder: &OwnedFd, name: &OsStr) -> bool {
        let Ok(name) = CString::new(name.as_bytes()) else {
            return false;
        };
        // SAFETY: the name and the descriptor are valid for the call; the open cannot block.
        let fd = unsafe {
            libc::openat(
                folder.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return false;
        }
        // SAFETY: the call returned a descriptor nothing else owns.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        if owned_by_caller(&owned, libc::S_IFREG).is_err() {
            return false;
        }
        // SAFETY: the descriptor is owned for the call.
        let free = unsafe { libc::flock(owned.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0;
        !free
    }

    impl Drop for Ticket {
        fn drop(&mut self) {
            unlink(&self.folder, OsStr::from_bytes(self.name.to_bytes()));
            // An empty line folder goes too; a waiter that joins meanwhile makes it again.
            if let Ok(top) = folder(&self.parent, &c(FOLDER), false) {
                // SAFETY: both arguments are valid for the call; it fails while tickets remain.
                unsafe { libc::unlinkat(top.as_raw_fd(), self.line.as_ptr(), libc::AT_REMOVEDIR) };
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "cargo_lease_turn_tests.rs"]
mod tests;
