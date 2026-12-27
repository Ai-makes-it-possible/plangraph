//! Exclusive lock on a one-byte lock file (plan rev 6.4, R3a).
//!
//! The lock protects longer-running critical sections such as the slot table
//! rewrite. It is advisory and always non-blocking: `try_lock` makes exactly
//! one attempt and reports `None` when somebody else holds the lock, while
//! `lock_with_retry` repeats non-blocking attempts with a jittered 5-50 ms
//! sleep between them until the deadline. A blocking lock call is never made,
//! so no worker can hang on a stale holder.
//!
//! Creating the lock file is idempotent; the file itself is never deleted,
//! only locked and unlocked. The guard unlocks on drop.

use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

/// Lock plumbing: OS errors and the retry deadline passing.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("lock not acquired before the deadline")]
    Timeout,
}

/// Holds the exclusive lock; the file unlocks when the guard drops.
#[derive(Debug)]
pub struct LockGuard {
    file: File,
}

#[cfg(unix)]
impl std::os::fd::AsFd for LockGuard {
    /// Borrow the locked file when transferring the hold across exec.
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.file.as_fd()
    }
}

/// Confirm that the recorded process still holds this lock when reporting its identity.
#[cfg(target_os = "linux")]
pub fn held_by(path: &Path, pid: u32) -> bool {
    crate::disk_runtime::cargo_lock_holders::held_by(path, pid)
}

#[cfg(target_os = "linux")]
impl LockGuard {
    /// Check that this held descriptor belongs to the expected lock anchor.
    pub(crate) fn holds_identity(&self, (device, inode): (u64, u64)) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.file
            .metadata()
            .is_ok_and(|meta| meta.dev() == device && meta.ino() == inode)
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        unlock(&self.file);
    }
}

/// One non-blocking attempt to take the exclusive lock on `path`.
///
/// `Ok(Some(_))` = acquired, `Ok(None)` = held by somebody else right now.
/// The lock file is created on first use; creating it again is a no-op.
pub fn try_lock(path: &Path) -> Result<Option<LockGuard>, LockError> {
    // Never truncate: the file is only ever a lock anchor.
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    lock_open_file(file)
}

/// Lock an existing regular file without following a replacement symlink or blocking on a FIFO.
#[cfg(unix)]
pub(crate) fn try_existing_lock(path: &Path) -> Result<Option<LockGuard>, LockError> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("invalid writer lock file").into());
    }
    lock_open_file(file)
}

/// Attempt one nonblocking lock on an already opened descriptor.
fn lock_open_file(file: File) -> Result<Option<LockGuard>, LockError> {
    if lock_exclusive_nb(&file)? {
        Ok(Some(LockGuard { file }))
    } else {
        Ok(None)
    }
}

/// Whether somebody holds the exclusive lock of `file`. The probe takes a shared lock, so two
/// probes never read each other as a holder, and it works on a read-only descriptor.
#[cfg(target_os = "linux")]
pub(crate) fn held_exclusively(file: &File) -> std::io::Result<bool> {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock on a valid descriptor that outlives both calls.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        unlock(file);
        return Ok(false);
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock {
        Ok(true)
    } else {
        Err(error)
    }
}

/// Keep trying `try_lock` until the deadline, sleeping 5-50 ms (jittered via
/// `rng`) between attempts. Never blocks in a lock call: each attempt is
/// non-blocking, and `LockError::Timeout` means the deadline passed while the
/// lock stayed held.
pub fn lock_with_retry(
    path: &Path,
    deadline: Duration,
    rng: &mut impl rand::Rng,
) -> Result<LockGuard, LockError> {
    let end = Instant::now() + deadline;
    loop {
        if let Some(guard) = try_lock(path)? {
            return Ok(guard);
        }
        let now = Instant::now();
        if now >= end {
            return Err(LockError::Timeout);
        }
        let jitter = Duration::from_millis(rng.random_range(5u64..=50u64));
        std::thread::sleep(jitter.min(end - now));
    }
}

/// Take a lock within the budget using a thread-local source of retry jitter.
pub fn lock_for(path: &Path, budget: Duration) -> Result<LockGuard, LockError> {
    lock_with_retry(path, budget, &mut rand::rng())
}

/// Pin a private regular lock inode and never follow its leaf as a link.
pub fn lock_private(path: &Path, budget: Duration) -> Result<LockGuard, LockError> {
    let file = private_anchor(path)?;
    let end = Instant::now() + budget;
    while !lock_exclusive_nb(&file)? {
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(LockError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(20).min(remaining));
    }
    Ok(LockGuard { file })
}

#[cfg(unix)]
/// Open and check a Unix lock file on the same descriptor that will be locked.
fn private_anchor(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid does not reference caller memory.
    if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } || metadata.nlink() != 1
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "lock must be a private regular file",
        ));
    }
    if metadata.mode() & 0o077 != 0 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

#[cfg(windows)]
/// Open a lock under the private run directory without following reparse points.
fn private_anchor(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "lock must be a regular file",
        ));
    }
    Ok(file)
}

/// Exclusive, non-blocking lock. `Ok(false)` = held by somebody else.
#[cfg(unix)]
fn lock_exclusive_nb(file: &File) -> Result<bool, std::io::Error> {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock on a valid fd; the file outlives the lock.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.kind() == std::io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(err)
    }
}

#[cfg(unix)]
fn unlock(file: &File) {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock on a valid fd; errors are best-effort on drop.
    unsafe {
        libc::flock(file.as_raw_fd(), libc::LOCK_UN);
    }
}

/// Exclusive, non-blocking lock via `LockFileEx`. `Ok(false)` = held by
/// somebody else (ERROR_LOCK_VIOLATION with FAIL_IMMEDIATELY).
#[cfg(windows)]
fn lock_exclusive_nb(file: &File) -> Result<bool, std::io::Error> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    // SAFETY: valid handle, stack-overlapped outlives the call, one byte.
    let ok = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        )
    };
    if ok != 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        Ok(false)
    } else {
        Err(err)
    }
}

#[cfg(windows)]
fn unlock(file: &File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    // SAFETY: valid handle, stack-overlapped outlives the call, one byte.
    unsafe {
        UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &mut overlapped);
    }
}
