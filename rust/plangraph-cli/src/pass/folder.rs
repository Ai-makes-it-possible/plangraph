//! The pass folder: the files of one role, shared with `run.sh` and `wait.sh`.

use crate::atomic;
use pg_worker_core::run::record_io::ensure_private_dir;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const LOCK_WAIT: Duration = Duration::from_secs(10);
pub(crate) const SEEN: &str = "seen";

/// A folder that holds `ROLE.events`, `ROLE.seen`, `ROLE.urgent` and `ROLE.lock`.
#[derive(Clone, Debug)]
pub struct Folder(pub PathBuf);

impl Folder {
    /// The file of a role; callers have checked the role with `safe_name`.
    pub fn file(&self, role: &str, kind: &str) -> PathBuf {
        self.0.join(format!("{role}.{kind}"))
    }

    /// Whether a session of the role has waited or run something on this computer.
    pub fn knows(&self, role: &str) -> bool {
        ["events", SEEN, "lock"]
            .iter()
            .any(|kind| self.file(role, kind).is_file())
    }

    /// Make the folder, open to its user only; one that exists stays as it is.
    pub fn create(&self) -> io::Result<()> {
        ensure_private_dir(&self.0)
    }

    /// How many lines of the role's events it has seen.
    pub fn seen(&self, role: &str) -> usize {
        read(&self.file(role, SEEN))
            .ok()
            .and_then(|bytes| seen_count(&bytes))
            .unwrap_or(0)
    }

    /// The modification time of a valid seen mark, using the same file for both reads.
    pub(crate) fn last_wait(&self, role: &str) -> io::Result<Option<SystemTime>> {
        let path = self.file(role, SEEN);
        let mut file = match open(OpenOptions::new().read(true), &path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        seen_count(&read_all(&mut file)?).ok_or(io::ErrorKind::InvalidData)?;
        file.metadata()?.modified().map(Some)
    }

    /// Open the role's wait lock with the access used by the waiter.
    pub(crate) fn open_wait_lock(&self, role: &str, create: bool) -> io::Result<File> {
        open(
            OpenOptions::new()
                .write(true)
                .create(create)
                .truncate(false),
            &self.file(role, "lock"),
        )
    }

    /// A competing exclusive lock means a wait is active. An absent lock is idle.
    pub(crate) fn wait_running(&self, role: &str) -> io::Result<bool> {
        match self.open_wait_lock(role, false) {
            Ok(lock) => match lock.try_lock() {
                Ok(()) => Ok(false),
                Err(TryLockError::WouldBlock) => Ok(true),
                Err(TryLockError::Error(error)) => Err(error),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Whether the role has seen line `number`; a mark past the end is one of an older file.
    pub fn has_seen(&self, role: &str, number: usize) -> io::Result<bool> {
        let seen = self.seen(role);
        Ok(seen >= number && seen <= lines(&self.file(role, "events"))?.len())
    }

    /// Append `AT REST` to the urgent file, unless the role has it or has seen events line
    /// `number`.
    pub fn urgent_once(&self, role: &str, number: usize, at: &str, rest: &str) -> io::Result<()> {
        let path = self.file(role, "urgent");
        let _lock = atomic::lock_for(&path, LOCK_WAIT)?;
        let rest = one_line(rest);
        // In this order: a wait stores its mark before it removes what it took.
        if find(&path, &rest)?.is_some()
            || find(&self.file(role, "urgent.taken"), &rest)?.is_some()
            || self.has_seen(role, number)?
        {
            return Ok(());
        }
        write_line(&path, &format!("{at} {rest}"))
    }
}

/// An empty or malformed mark does not record an event count.
fn seen_count(bytes: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(bytes).trim().parse().ok()
}

/// The time of day that begins a line, in UTC.
pub fn clock(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%H:%M").to_string()
}

/// A text that stays on one line.
pub fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Open a file of a pass folder: a regular file only, never through a link, never blocking.
pub fn open(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let file = options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("target must be a regular file"));
    }
    Ok(file)
}

/// The bytes of a file of a pass folder.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    read_all(&mut open(OpenOptions::new().read(true), path)?)
}

/// Read all bytes from a file opened through the pass folder's rules.
fn read_all(file: &mut File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The whole lines of a file; what a write has not ended is not one yet.
pub fn lines(path: &Path) -> io::Result<Vec<String>> {
    let bytes = match read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(String::from_utf8_lossy(&bytes)
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
        .map(str::to_owned)
        .collect())
}

/// Append one whole line; a line that a cut-off write left open is ended first.
pub fn append(path: &Path, line: &str) -> io::Result<()> {
    let _lock = atomic::lock_for(path, LOCK_WAIT)?;
    write_line(path, line)
}

/// Append `AT REST` unless a line says `REST` already; the number of that line, from 1.
pub fn append_once(path: &Path, at: &str, rest: &str) -> io::Result<usize> {
    let _lock = atomic::lock_for(path, LOCK_WAIT)?;
    let rest = one_line(rest);
    if let Some(number) = find(path, &rest)? {
        return Ok(number);
    }
    write_line(path, &format!("{at} {rest}"))?;
    find(path, &rest)?.ok_or_else(|| io::Error::other("the appended line is gone"))
}

/// The number of the last line that says `rest` after its time.
fn find(path: &Path, rest: &str) -> io::Result<Option<usize>> {
    let said = |line: &String| line.split_once(' ').is_some_and(|(_, said)| said == rest);
    Ok(lines(path)?.iter().rposition(said).map(|place| place + 1))
}

/// Check an existing append destination with the writer's open flags, without creating it.
pub(crate) fn check_append(path: &Path) -> io::Result<()> {
    match open_append(path, false) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Open a line file for read and append, creating it only for an actual append.
fn open_append(path: &Path, create: bool) -> io::Result<File> {
    open(
        OpenOptions::new().read(true).append(true).create(create),
        path,
    )
}

/// One write of one line, under the lock of the file.
fn write_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = open_append(path, true)?;
    let mut whole = one_line(line);
    if file.seek(SeekFrom::End(0))? > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            whole.insert(0, '\n');
        }
    }
    whole.push('\n');
    file.write_all(whole.as_bytes())
}
