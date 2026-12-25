//! The pass folder: the files of one role, shared with `run.sh` and `wait.sh`.

use crate::atomic;
use pg_worker_core::run::record_io::ensure_private_dir;
use std::fs::{self, OpenOptions};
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

    /// Whether a session of the role has waited or run something on this computer.
    pub fn knows(&self, role: &str) -> bool {
        ["events", "seen", "lock"]
            .iter()
            .any(|kind| self.file(role, kind).is_file())
    }

    /// Make the folder, open to its user only; one that exists stays as it is.
    pub fn create(&self) -> io::Result<()> {
        ensure_private_dir(&self.0)
    }

    /// How many lines of the role's events it has seen.
    pub fn seen(&self, role: &str) -> usize {
        fs::read_to_string(self.file(role, "seen"))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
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

/// The whole lines of a file; what a write has not ended is not one yet.
pub fn lines(path: &Path) -> io::Result<Vec<String>> {
    let bytes = match fs::read(path) {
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
    let find = || -> io::Result<Option<usize>> {
        let said = |line: &String| line.split_once(' ').is_some_and(|(_, said)| said == rest);
        Ok(lines(path)?.iter().rposition(said).map(|place| place + 1))
    };
    if let Some(number) = find()? {
        return Ok(number);
    }
    write_line(path, &format!("{at} {rest}"))?;
    find()?.ok_or_else(|| io::Error::other("the appended line is gone"))
}

/// One write of one line, under the lock of the file.
fn write_line(path: &Path, line: &str) -> io::Result<()> {
    atomic::regular(path)?;
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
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
