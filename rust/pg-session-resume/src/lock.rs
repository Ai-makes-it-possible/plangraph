//! One tick at a time: a kernel-held lock (flock) on a stable file. The kernel drops
//! it when the owner dies, so there is no stale-lock cleanup and no window in which a
//! second tick could see a half-written lock file.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::Path;

pub struct Lock {
    _file: File, // held for its lifetime: closing it releases the kernel lock
}

pub enum LockError {
    Busy,
    Io,
}

impl Lock {
    /// The tick's legacy lock entry point.
    pub fn acquire(path: &Path) -> Option<Lock> {
        Self::try_acquire(path).ok()
    }

    /// Acquire a stable lock and distinguish contention from I/O failure.
    pub fn try_acquire(path: &Path) -> Result<Lock, LockError> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .mode(0o600);
        }
        let mut file = options.open(path).map_err(|_| LockError::Io)?;
        if !file.metadata().map_err(|_| LockError::Io)?.is_file() {
            return Err(LockError::Io);
        }
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(LockError::Busy),
            Err(TryLockError::Error(_)) => return Err(LockError::Io),
        }
        // For humans only; the lock is the kernel's, not this text.
        let _ = file
            .set_len(0)
            .and_then(|_| write!(file, "{}", std::process::id()));
        Ok(Lock { _file: file })
    }
}
