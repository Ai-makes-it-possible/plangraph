//! Home folders, as the user database of the host names them.

use std::{io, path::PathBuf};

/// The home folder of the named user.
#[cfg(unix)]
pub(crate) fn user_home(user: &str) -> io::Result<PathBuf> {
    let name = std::ffi::CString::new(user)?;
    // SAFETY: `home_of` passes writable storage of the size it states.
    home_of(|entry, buffer, size, found| unsafe {
        libc::getpwnam_r(name.as_ptr(), entry, buffer, size, found)
    })?
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "named user has no home directory"))
}

#[cfg(not(unix))]
pub(crate) fn user_home(_: &str) -> io::Result<PathBuf> {
    Err(io::Error::other("named home expansion requires Unix"))
}

/// The home folder of the account this process runs as, whatever `HOME` says.
#[cfg(unix)]
pub fn account_home() -> io::Result<PathBuf> {
    // SAFETY: geteuid cannot fail.
    let account = unsafe { libc::geteuid() };
    // SAFETY: `home_of` passes writable storage of the size it states.
    home_of(|entry, buffer, size, found| unsafe {
        libc::getpwuid_r(account, entry, buffer, size, found)
    })?
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the account has no home directory"))
}

#[cfg(not(unix))]
pub fn account_home() -> io::Result<PathBuf> {
    Err(io::Error::other("the user database requires Unix"))
}

/// The home folder of the entry that `lookup` finds, or `None` without such an entry.
#[cfg(unix)]
fn home_of(
    lookup: impl Fn(*mut libc::passwd, *mut libc::c_char, usize, *mut *mut libc::passwd) -> libc::c_int,
) -> io::Result<Option<PathBuf>> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut buffer = vec![0u8; 16384];
    loop {
        let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut found = std::ptr::null_mut();
        // The returned fields stay valid while the buffer is alive.
        let result = lookup(
            entry.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        );
        if result == libc::ERANGE {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        if found.is_null() {
            return Ok(None);
        }
        // SAFETY: a successful lookup initialized the entry and its NUL-terminated directory.
        let directory = unsafe { std::ffi::CStr::from_ptr(entry.assume_init().pw_dir) };
        return Ok(Some(PathBuf::from(OsStr::from_bytes(directory.to_bytes()))));
    }
}
