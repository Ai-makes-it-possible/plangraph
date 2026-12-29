//! The pass folder: the files of one role, shared with `run.sh` and `wait.sh`.

use crate::atomic;
use pg_worker_core::run::record_io::ensure_private_dir;
use pg_worker_core::turn_budget::safe_name;
use std::fs;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LOCK_WAIT: Duration = Duration::from_secs(10);

/// A folder that holds `ROLE.events`, `ROLE.seen`, `ROLE.urgent` and `ROLE.lock`.
#[derive(Clone, Debug)]
pub struct Folder(pub PathBuf);

impl Folder {
    /// The file of a role; callers have checked the role with `safe_name`.
    pub fn file(&self, role: &str, kind: &str) -> PathBuf {
        self.0.join(format!("{role}.{kind}"))
    }

    /// Whether a wait is holding its lock or has left a seen mark, and events can be opened.
    pub fn knows(&self, role: &str) -> bool {
        if !safe_name(role) {
            return false;
        }
        let reading = |kind| open(OpenOptions::new().read(true), &self.file(role, kind));
        let listener = reading("seen").is_ok()
            || reading("lock").is_ok_and(|lock| {
                matches!(lock.try_lock_shared(), Err(fs::TryLockError::WouldBlock))
            });
        listener
            && match open(
                OpenOptions::new().read(true).append(true),
                &self.file(role, "events"),
            ) {
                Ok(_) => true,
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            }
    }

    /// Whether any role in this folder has evidence from a wait and a usable destination.
    pub fn has_listener(&self) -> bool {
        fs::read_dir(&self.0)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| {
                        name.strip_suffix(".seen")
                            .or_else(|| name.strip_suffix(".lock"))
                    })
                    .is_some_and(|role| self.knows(role))
            })
    }

    /// Make the folder, open to its user only; one that exists stays as it is.
    pub fn create(&self) -> io::Result<()> {
        ensure_private_dir(&self.0)
    }

    /// How many lines of the role's events it has seen.
    pub fn seen(&self, role: &str) -> usize {
        read(&self.file(role, "seen"))
            .ok()
            .and_then(|bytes| String::from_utf8_lossy(&bytes).trim().parse().ok())
            .unwrap_or(0)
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
    let mut bytes = Vec::new();
    open(OpenOptions::new().read(true), path)?.read_to_end(&mut bytes)?;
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

/// One write of one line, under the lock of the file.
fn write_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = open(
        OpenOptions::new().read(true).append(true).create(true),
        path,
    )?;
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
