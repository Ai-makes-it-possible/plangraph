//! Private, same-directory atomic replacement and bounded Windows sharing retries.
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Seek, Write},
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
    atomic_write_private_checked(path, bytes, &|| Ok(()))
}

/// [`atomic_write_private`] that asks `check` before it starts and directly before the rename.
/// On its error nothing is published and no temporary file stays.
pub(crate) fn atomic_write_private_checked(
    path: &Path,
    bytes: &[u8],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    atomic_write_private_with_parent(path, bytes, true, check)
}

/// Whether a write of `path` is between its temporary file and its rename.
#[cfg(test)]
pub(crate) fn staged(path: &Path) -> bool {
    let prefix = format!(".{}-", path.file_name().unwrap().to_string_lossy());
    fs::read_dir(path.parent().unwrap()).is_ok_and(|rows| {
        rows.flatten()
            .any(|row| row.file_name().to_string_lossy().starts_with(&prefix))
    })
}

#[cfg(test)]
thread_local!(static SYNCED: std::cell::RefCell<Option<std::path::PathBuf>> = Default::default());

/// Whether this thread's write of `path` is between its file sync and its rename.
#[cfg(test)]
pub(crate) fn synced(path: &Path) -> bool {
    SYNCED.with(|synced| synced.borrow().as_deref() == Some(path))
}

/// Open an untrusted path without blocking or following a link. Anything but a regular file is
/// refused with `InvalidInput` (a FIFO would block a plain open); a missing file stays `NotFound`.
pub fn open_regular(path: &Path) -> io::Result<fs::File> {
    let refuse = || io::Error::new(io::ErrorKind::InvalidInput, "not a regular file");
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(refuse());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(refuse())
    }
}

/// Write a private record atomically in a directory managed by the caller.
pub fn atomic_write_private_in_existing_dir(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_private_with_parent(path, bytes, false, &|| Ok(()))
}

fn atomic_write_private_with_parent(
    path: &Path,
    bytes: &[u8],
    create_parent: bool,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    // Past a time limit a write makes no file call at all.
    check()?;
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
        #[cfg(test)]
        SYNCED.with(|synced| synced.replace(Some(path.to_path_buf())));
        drop(file);
        retry(
            24,
            || check().and_then(|()| fs::rename(&temp, path)),
            transient,
            |attempt| std::thread::sleep(retry_delay(attempt)),
        )
    })();
    #[cfg(test)]
    SYNCED.with(|synced| synced.take());
    let _ = fs::remove_file(temp);
    result
}

/// Append `bytes` to an owner-only file and sync it.
pub fn append_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = open_append(path, false)?;
    file.write_all(bytes)?;
    #[cfg(test)]
    std::thread::sleep(SLOW.take());
    file.sync_all()
}

#[cfg(test)]
thread_local!(static SLOW: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) });

/// Make this thread's next [`append_private`] sync take `delay` longer, as a busy disk does.
#[cfg(test)]
pub(crate) fn delay_next_sync(delay: Duration) {
    SLOW.set(delay);
}

/// Append `row` in one write that starts on a line of its own. A write that ends short is an
/// error and leaves what it wrote, followed by a line break where that byte still fits: nothing
/// is cut off. The next row written after this call returned stands on its own line.
pub fn append_private_whole(path: &Path, row: &[u8]) -> io::Result<()> {
    let mut file = open_append(path, true)?;
    let mut last = *b"\n";
    let length = file.seek(io::SeekFrom::End(0))?;
    if length > 0 {
        file.seek(io::SeekFrom::Start(length - 1))?;
        file.read_exact(&mut last)?;
    }
    let ends_mid_row = last != *b"\n";
    let line = [if ends_mid_row { &b"\n"[..] } else { b"" }, row].concat();
    if write_row(&mut file, &line)? != line.len() {
        // The next writer may add no break of its own; the short row stays the error.
        let _ = file.write(b"\n");
        return Err(io::Error::new(io::ErrorKind::WriteZero, "row ended short"));
    }
    file.sync_all()
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static SHORT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// End this thread's next row write after `bytes`, as a volume that fills up ends it.
#[cfg(any(test, feature = "test-support"))]
pub fn end_next_row_after(bytes: usize) {
    SHORT.set(Some(bytes));
}

/// The one write of a row.
fn write_row(file: &mut fs::File, line: &[u8]) -> io::Result<usize> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(bytes) = SHORT.take() {
        return file.write(&line[..bytes.min(line.len())]);
    }
    file.write(line)
}

/// Open an owner-only file for appending, creating it and its directory.
fn open_append(path: &Path, read: bool) -> io::Result<fs::File> {
    ensure_private_dir(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut options = OpenOptions::new();
    options.read(read).append(true).create(true);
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
    fn a_write_without_budget_makes_no_folder_and_no_temporary_file() {
        let fixture = tempfile::tempdir().unwrap();
        let folder = fixture.path().join("records");
        let over = || Err(io::ErrorKind::TimedOut.into());
        let refused = atomic_write_private_checked(&folder.join("record"), b"late", &over);
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(!folder.exists());
    }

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
