//! Resume a Linux directory listing using its filesystem offset and identity.
use crate::cargo_pool_trim::stamp;
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CStr, OsStr},
    fs::File,
    io::{self, Seek, SeekFrom},
    os::fd::{AsRawFd, IntoRawFd},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr::NonNull,
};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Listing {
    stamp: Option<(u64, u64, i64, i64, i64, i64)>,
    offset: libc::off_t,
    finished: bool,
    dirs: Vec<Vec<u8>>,
}

impl Listing {
    /// Extend the listing within the budget. A changed directory needs a new listing.
    pub fn extend(&mut self, root: &Path, permit: &mut impl FnMut() -> bool) -> io::Result<bool> {
        let mut file = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)?;
        let observed = stamp(&file.metadata()?);
        if self.stamp != Some(observed) {
            *self = Self {
                stamp: Some(observed),
                ..Self::default()
            };
        }
        if self.finished {
            return Ok(true);
        }
        file.seek(SeekFrom::Start(
            self.offset.try_into().map_err(io::Error::other)?,
        ))?;
        let stream = Dir::open(file)?;
        while let Some((offset, name)) = stream.next()? {
            if !permit() {
                return Ok(false);
            }
            if let Some(name) = name {
                self.dirs.push(name);
            }
            self.offset = offset;
        }
        self.finished = stamp(&root.symlink_metadata()?) == observed;
        Ok(self.finished)
    }

    /// Project saved entry names back onto this root without requiring UTF-8.
    pub fn paths<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
        self.dirs.iter().filter_map(move |name| {
            let name = OsStr::from_bytes(name);
            let path = Path::new(name);
            // Saved state is data. Accept only one plain component.
            let mut parts = path.components();
            match (parts.next(), parts.next()) {
                (Some(std::path::Component::Normal(part)), None) if part == name => {
                    Some(root.join(part))
                }
                _ => None,
            }
        })
    }
}

struct Dir(NonNull<libc::DIR>);

impl Dir {
    /// Transfer the already-positioned Linux file descriptor to readdir.
    fn open(file: File) -> io::Result<Self> {
        // SAFETY: the descriptor is open and remains owned by `file` on failure.
        let stream = unsafe { libc::fdopendir(file.as_raw_fd()) };
        let stream = NonNull::new(stream).ok_or_else(io::Error::last_os_error)?;
        let _ = file.into_raw_fd();
        Ok(Self(stream))
    }

    /// Read one entry, distinguishing EOF from an error.
    fn next(&self) -> io::Result<Option<(libc::off_t, Option<Vec<u8>>)>> {
        // SAFETY: the stream is uniquely owned and readdir's fields and NUL-terminated name
        // are read before the next call. The record can be shorter than a full dirent.
        unsafe {
            loop {
                *libc::__errno_location() = 0;
                let entry = libc::readdir(self.0.as_ptr());
                if entry.is_null() {
                    let error = io::Error::last_os_error();
                    return if error.raw_os_error() == Some(0) {
                        Ok(None)
                    } else {
                        Err(error)
                    };
                }
                let name = CStr::from_ptr(std::ptr::addr_of!((*entry).d_name).cast()).to_bytes();
                if matches!(name, b"." | b"..") {
                    continue;
                }
                let directory = matches!((*entry).d_type, libc::DT_DIR | libc::DT_UNKNOWN);
                return Ok(Some(((*entry).d_off, directory.then(|| name.to_vec()))));
            }
        }
    }
}

impl Drop for Dir {
    /// Close the stream and its descriptor.
    fn drop(&mut self) {
        // SAFETY: the stream was opened by fdopendir and is closed only here.
        unsafe { libc::closedir(self.0.as_ptr()) };
    }
}
