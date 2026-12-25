//! Moves and links that can be undone, none of which replaces anything.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// `(target, at)`: make `at` a link to `target`.
pub(super) type Link = fn(&Path, &Path) -> io::Result<()>;

enum Step {
    Renamed { from: PathBuf, to: PathBuf },
    Linked { target: PathBuf, at: PathBuf },
}

#[derive(Default)]
pub(super) struct Transaction(Vec<Step>);

impl Transaction {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        rename_new(from, to)?;
        self.0.push(Step::Renamed {
            from: from.into(),
            to: to.into(),
        });
        Ok(())
    }
    pub fn link(&mut self, target: &Path, at: &Path, link: Link) -> io::Result<()> {
        link(target, at)?;
        self.0.push(Step::Linked {
            target: target.into(),
            at: at.into(),
        });
        Ok(())
    }
    /// Undo in reverse. A name somebody else took since is left to them and reported.
    pub fn rollback(&mut self) -> bool {
        let mut complete = true;
        while let Some(step) = self.0.pop() {
            complete &= match step {
                Step::Renamed { from, to } => rename_new(&to, &from).is_ok(),
                Step::Linked { target, at } => {
                    fs::read_link(&at).is_ok_and(|held| held == target)
                        && fs::remove_file(&at).is_ok()
                }
            };
        }
        complete
    }
}

#[cfg(unix)]
pub(super) fn symlink(target: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}
#[cfg(windows)]
pub(super) fn symlink(target: &Path, at: &Path) -> io::Result<()> {
    if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, at)
    } else {
        std::os::windows::fs::symlink_file(target, at)
    }
}
#[cfg(not(any(unix, windows)))]
pub(super) fn symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(target_os = "linux")]
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings live through the call; NOREPLACE forbids replacing.
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[cfg(windows)]
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = from.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: both terminated buffers live through the call; no replace flag is set.
    let moved = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(from.as_ptr(), to.as_ptr(), 0)
    };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[cfg(not(any(target_os = "linux", windows)))]
pub(super) fn rename_new(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
