//! The bounded reader of one run record file, shared by the MCP service and the admission guard.
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::Value;
use std::{io::Read, path::Path};

pub const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;

/// Why a record file gave no value: it is not there (a run that vanished meanwhile), or it is
/// there and cannot be trusted (not a regular file, too large, unreadable, not JSON).
#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    Missing,
    Invalid,
}

/// Open a regular file without following a link or blocking on a pipe.
pub fn open_record(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other("invalid run record"));
        }
    }
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("invalid run record"));
    }
    Ok(file)
}

/// Open an owned file beneath a configured directory, checking each opened descriptor.
/// Configuration readers may also require an owned root or a file with private permissions.
#[cfg(unix)]
pub fn open_owned(
    root: &Path,
    directories: &[&str],
    name: &str,
    check_root: bool,
    private: bool,
) -> std::io::Result<std::fs::File> {
    use std::{
        ffi::CString,
        fs::{File, OpenOptions},
        io,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
    };

    const NO_LINK: i32 = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: geteuid takes no arguments.
    let owner = unsafe { libc::geteuid() };
    let check = |file: &File, mask| -> io::Result<()> {
        let metadata = file.metadata()?;
        if metadata.uid() != owner || metadata.mode() & mask != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "untrusted file owner or permissions",
            ));
        }
        Ok(())
    };
    let open_at = |parent: &File, name: &str, flags| -> io::Result<File> {
        if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name)) {
            return Err(io::Error::other("invalid file component"));
        }
        let name = CString::new(name)?;
        // SAFETY: the parent descriptor and terminated filename stay live for the call.
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), NO_LINK | flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned an owned descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    };

    let mut parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    if check_root {
        check(&parent, 0o022)?;
    }
    for component in directories {
        parent = open_at(&parent, component, libc::O_DIRECTORY)?;
        check(&parent, 0o022)?;
    }
    let file = open_at(&parent, name, libc::O_NONBLOCK)?;
    check(&file, if private { 0o077 } else { 0o022 })?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("invalid file type"));
    }
    Ok(file)
}

/// Refuse owned evidence if its filesystem permissions cannot be verified.
#[cfg(not(unix))]
pub fn open_owned(
    _: &Path,
    _: &[&str],
    _: &str,
    _: bool,
    _: bool,
) -> std::io::Result<std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "file ownership cannot be verified",
    ))
}

/// Read a record from an already checked file descriptor within the record size limit.
pub fn read_opened(file: std::fs::File) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(std::io::Error::other("run record exceeds size limit"));
    }
    Ok(bytes)
}

/// The JSON value of a record file, read within `MAX_RECORD_BYTES`.
pub fn read_json(path: &Path) -> Result<Value, ReadError> {
    serde_json::from_slice(&read_bytes(path)?).map_err(|_| ReadError::Invalid)
}

/// The bytes of a record file, for a caller that reads only part of them.
pub fn read_bytes(path: &Path) -> Result<Vec<u8>, ReadError> {
    let read = || -> std::io::Result<Vec<u8>> {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
            return Err(std::io::Error::other("invalid run record"));
        }
        read_opened(open_record(path)?)
    };
    read().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ReadError::Missing
        } else {
            ReadError::Invalid
        }
    })
}

/// The top-level `head_sha` of a record, also of one that is damaged after it.
pub fn head_sha(bytes: &[u8]) -> Option<String> {
    struct Record<'a>(&'a mut Option<String>);
    impl<'de> Visitor<'de> for Record<'_> {
        type Value = ();
        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("a run record")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                let value = map.next_value::<Value>()?;
                if key == "head_sha" {
                    *self.0 = value.as_str().map(str::to_owned);
                }
            }
            Ok(())
        }
    }
    let mut head = None;
    // The error of a damaged record comes after the fields that are whole.
    let _ = serde_json::Deserializer::from_slice(bytes).deserialize_map(Record(&mut head));
    head
}
