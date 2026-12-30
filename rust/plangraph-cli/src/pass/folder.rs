//! The pass folder: the files of one role, shared with `run.sh` and `wait.sh`.

use crate::atomic;
use pg_worker_core::run::record_io::ensure_private_dir;
use pg_worker_core::turn_budget::safe_name;
use std::ffi::CString;
use std::fs;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LOCK_WAIT: Duration = Duration::from_secs(10);

/// Device, inode and modification time of a published seen mark.
pub(crate) type SeenVersion = (u64, u64, i64, i64);

/// A folder that holds `ROLE.events`, `ROLE.seen`, `ROLE.urgent` and `ROLE.lock`.
#[derive(Clone, Debug)]
pub struct Folder(pub PathBuf);

impl Folder {
    /// The file of a role; callers have checked the role with `safe_name`.
    pub fn file(&self, role: &str, kind: &str) -> PathBuf {
        self.0.join(format!("{role}.{kind}"))
    }

    /// Whether the role has completed a wait or holds its live wait lock.
    pub fn knows(&self, role: &str) -> bool {
        self.knows_with(role, waiter_holds_lock)
    }

    /// Observe current waiting on Linux; other Unix systems recognise completed waits.
    pub(crate) fn listening(&self, role: &str) -> bool {
        if cfg!(target_os = "linux") {
            safe_name(role) && waiter_holds_lock(&self.file(role, "lock"))
        } else {
            self.knows(role)
        }
    }

    /// Read registration across a wait that can finish during the lock observation.
    fn knows_with(&self, role: &str, lock_is_held: impl FnOnce(&Path) -> bool) -> bool {
        if !safe_name(role) {
            return false;
        }
        if self.seen_count(role).is_some() || lock_is_held(&self.file(role, "lock")) {
            return true;
        }
        // A first wait stores its mark before releasing the lock observed above.
        self.seen_count(role).is_some()
    }

    /// Whether a role other than the one already checked has a usable listener.
    pub(crate) fn has_other_listener(&self, checked: &str) -> bool {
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
                    .is_some_and(|role| {
                        role != checked && self.knows(role) && self.can_append(role)
                    })
            })
    }

    /// Whether the role has a queue from `pass run` or evidence of a wait.
    pub(crate) fn can_queue(&self, role: &str) -> bool {
        safe_name(role)
            && (self.knows(role)
                || fs::symlink_metadata(self.file(role, "events")).is_ok_and(|m| m.is_file()))
    }

    /// Check the files used for normal and urgent notices without creating or locking any.
    pub(crate) fn can_append(&self, role: &str) -> bool {
        ["events", "urgent"].into_iter().all(|kind| {
            can_update(
                &self.file(role, kind),
                OpenOptions::new().read(true).append(true),
            )
        }) && can_open(
            OpenOptions::new().read(true),
            &self.file(role, "urgent.taken"),
        )
    }

    /// Make the folder, open to its user only; one that exists stays as it is.
    pub fn create(&self) -> io::Result<()> {
        ensure_private_dir(&self.0)
    }

    /// How many lines of the role's events it has seen.
    pub fn seen(&self, role: &str) -> usize {
        self.seen_count(role).unwrap_or(0)
    }

    /// A count distinguishes a completed wait from an absent or malformed mark.
    fn seen_count(&self, role: &str) -> Option<usize> {
        read(&self.file(role, "seen"))
            .ok()
            .and_then(|bytes| std::str::from_utf8(&bytes).ok()?.trim().parse().ok())
    }

    /// Identify the seen mark that a later acknowledgment must supersede.
    pub(crate) fn seen_version(&self, role: &str) -> Option<SeenVersion> {
        let file = open(OpenOptions::new().read(true), &self.file(role, "seen")).ok()?;
        let m = file.metadata().ok()?;
        Some((m.dev(), m.ino(), m.mtime(), m.mtime_nsec()))
    }

    /// Check the notice itself before accepting a count from an events file.
    pub(crate) fn has_seen_notice(
        &self,
        role: &str,
        number: usize,
        rest: &str,
    ) -> io::Result<bool> {
        let seen = self.seen(role);
        let events = lines(&self.file(role, "events"))?;
        Ok(seen >= number
            && seen <= events.len()
            && number
                .checked_sub(1)
                .and_then(|index| events.get(index))
                .and_then(|line| line.split_once(' '))
                .is_some_and(|(_, message)| message == rest))
    }

    /// Locate an existing notice for a retry or a folder handoff.
    pub(crate) fn notice_line(&self, role: &str, rest: &str) -> io::Result<Option<usize>> {
        find(&self.file(role, "events"), &one_line(rest))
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
            || self.has_seen_notice(role, number, &rest)?
        {
            return Ok(());
        }
        write_line(&path, &format!("{at} {rest}"))
    }
}

/// Observe the exclusive `flock` by device and inode without contending with `pass wait`.
#[cfg(target_os = "linux")]
fn waiter_holds_lock(path: &Path) -> bool {
    use std::io::{BufRead, BufReader};

    let Ok(file) = open(OpenOptions::new().write(true), path) else {
        return false;
    };
    let (Ok(meta), Ok(locks)) = (file.metadata(), File::open("/proc/locks")) else {
        return false;
    };
    let identity = format!(
        "{:02x}:{:02x}:{}",
        libc::major(meta.dev()),
        libc::minor(meta.dev()),
        meta.ino()
    );
    // The first field is the lock table entry number. A queued request has `->` next.
    BufReader::new(locks)
        .lines()
        .map_while(Result::ok)
        .any(|line| {
            let mut fields = line.split_ascii_whitespace().skip(1);
            fields.next() == Some("FLOCK")
                && fields.next() == Some("ADVISORY")
                && fields.next() == Some("WRITE")
                && fields.nth(1) == Some(identity.as_str())
        })
}

/// Systems without a lock table use completed waits as registration evidence.
#[cfg(not(target_os = "linux"))]
fn waiter_holds_lock(_: &Path) -> bool {
    false
}

/// Check if an atomic record can be read, locked and replaced without touching it.
pub(crate) fn can_replace(path: &Path) -> bool {
    can_update(path, OpenOptions::new().read(true))
}

/// Check the target, the directory where files are created, and the atomic writer's lock.
fn can_update(path: &Path, options: &mut OpenOptions) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let mut lock = name.to_os_string();
    lock.push(".plangraph-lock");
    let lock = path.with_file_name(lock);
    let lock_is_usable = match open(OpenOptions::new().write(true), &lock) {
        Ok(file) => file.metadata().is_ok_and(|m| {
            // SAFETY: geteuid is a read-only identity query.
            m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() }
        }),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    };
    lock_is_usable && can_open(options, path) && can_create_in(parent)
}

/// A missing file can be created once its parent directory is usable.
fn can_open(options: &mut OpenOptions, path: &Path) -> bool {
    match open(options, path) {
        Ok(_) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// Check the effective user's access to the directory or the first existing ancestor.
fn can_create_in(path: &Path) -> bool {
    if path.is_dir() {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: the path is NUL-terminated and remains alive for the call.
        return unsafe {
            libc::faccessat(
                libc::AT_FDCWD,
                path.as_ptr(),
                libc::R_OK | libc::W_OK | libc::X_OK,
                libc::AT_EACCESS,
            ) == 0
        };
    }
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
        && path.parent().is_some_and(can_create_in)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A first wait can publish its mark and release its lock during observation.
    #[test]
    fn registration_sees_the_mark_of_a_wait_that_just_finished() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder(dir.path().to_owned());
        let lock_path = folder.file("writer", "lock");
        let lock = File::create(&lock_path).unwrap();
        lock.try_lock().unwrap();
        assert!(folder.knows_with("writer", |path| {
            assert_eq!(path, lock_path);
            atomic::write(&folder.file("writer", "seen"), b"0\n").unwrap();
            drop(lock);
            assert!(!waiter_holds_lock(path));
            false
        }));
    }
}
