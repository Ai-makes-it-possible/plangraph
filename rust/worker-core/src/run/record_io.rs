//! Private, same-directory atomic replacement and bounded Windows sharing retries.
use std::{
    fs::{self, OpenOptions},
    io::{self, Seek, Write},
    path::Path,
    time::Duration,
};

/// Create any missing components with owner-only access.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    private_directory_builder().recursive(true).create(path)
}

/// Create a fresh owner-only directory without accepting an existing path.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    private_directory_builder().create(path)
}

/// Apply the shared directory mode before creating any path component.
fn private_directory_builder() -> fs::DirBuilder {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
}

/// Atomically create an owner-only temporary directory beneath an existing root.
pub(crate) fn private_temp_dir(
    root: &Path,
    prefix: &str,
    suffix: &str,
) -> io::Result<tempfile::TempDir> {
    let mut directory = tempfile::Builder::new();
    directory.prefix(prefix).suffix(suffix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        directory.permissions(fs::Permissions::from_mode(0o700));
    }
    directory.tempdir_in(root)
}

pub fn retry_delay(attempt: usize) -> Duration {
    Duration::from_millis(10 * attempt.saturating_add(1).min(20) as u64)
}

pub(crate) fn retry<T>(
    attempts: usize,
    mut operation: impl FnMut() -> io::Result<T>,
    transient: impl Fn(&io::Error) -> bool,
    mut sleep: impl FnMut(usize),
) -> io::Result<T> {
    assert!(attempts > 0);
    for attempt in 0..attempts {
        match operation() {
            Err(e) if attempt + 1 < attempts && transient(&e) => sleep(attempt),
            result => return result,
        }
    }
    unreachable!()
}
fn transient(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(5 | 32 | 33))
    }
    #[cfg(not(windows))]
    {
        let _ = error;
        false
    }
}

pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_private_with_parent(path, bytes, true)
}

/// Write a private record atomically in a directory managed by the caller.
pub fn atomic_write_private_in_existing_dir(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_private_with_parent(path, bytes, false)
}

fn atomic_write_private_with_parent(
    path: &Path,
    bytes: &[u8],
    create_parent: bool,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if create_parent {
        ensure_private_dir(parent)?;
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing file name"))?;
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!("-{:016x}", rand::random::<u64>()));
    let temp = parent.join(temp_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        retry(
            24,
            || fs::rename(&temp, path),
            transient,
            |attempt| std::thread::sleep(retry_delay(attempt)),
        )
    })();
    let _ = fs::remove_file(temp);
    result
}

/// Append `bytes` to an owner-only file and sync it.
pub fn append_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = open_append(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Append `bytes` in one write, or not at all: a write that ends short or does not reach the
/// disk is cut off again, so the next writer starts on a whole line.
pub fn append_private_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = open_append(path)?;
    let written = file.write(bytes)?;
    let kept = match written == bytes.len() {
        true => file.sync_all(),
        false => Err(io::Error::new(io::ErrorKind::WriteZero, "row ended short")),
    };
    if kept.is_err() {
        let end = file.stream_position()?;
        // Only while the file still ends with these bytes: a row appended after them stays.
        if file.metadata()?.len() == end {
            // The append handle cannot truncate on Windows.
            let cut = OpenOptions::new().write(true).open(path)?;
            cut.set_len(end - written as u64)?;
        }
    }
    kept
}

/// Open an owner-only file for appending, creating it and its directory.
fn open_append(path: &Path) -> io::Result<fs::File> {
    ensure_private_dir(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}
pub fn read_retry(path: &Path) -> io::Result<String> {
    retry(
        if cfg!(windows) { 20 } else { 1 },
        || fs::read_to_string(path),
        transient,
        |_| std::thread::sleep(Duration::from_millis(50)),
    )
}

/// Read an owner record from one regular descriptor, with a strict byte limit.
#[cfg(target_os = "linux")]
pub(crate) fn read_bounded_regular(path: &Path, limit: usize) -> io::Result<String> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(io::Error::other(
            "not a regular record within its size limit",
        ));
    }
    let mut text = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut text)?;
    if text.len() > limit {
        return Err(io::Error::other("record exceeds its size limit"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_managed_atomic_write_does_not_create_a_missing_directory() {
        let fixture = tempfile::tempdir().unwrap();
        let dir = fixture.path().join("managed");
        let path = dir.join("record");
        assert_eq!(
            atomic_write_private_in_existing_dir(&path, b"first")
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        atomic_write_private_in_existing_dir(&path, b"first").unwrap();
        atomic_write_private_in_existing_dir(&path, b"replacement").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
