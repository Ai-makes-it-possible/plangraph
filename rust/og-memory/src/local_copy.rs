//! One-way graph backup and offline retrieval for CLI recall.
use crate::{
    http::{self, Http},
    io::{Error, Snapshot},
};
use pg_worker_core::{
    disk_hygiene::Thresholds,
    disk_runtime::disk_space,
    lockfile,
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env::{self, VarError},
    fs::File,
    io::{self, BufRead, BufReader, Read},
    num::NonZeroU64,
    path::Path,
};

const FILE: &str = "graph-copy.jsonl";
pub(crate) const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_HEADER: u64 = 1024;

#[derive(Debug)]
pub enum CopyError {
    Transport(Error),
    Storage,
    InProgress,
    /// The disk has `free_bytes`; reserve plus copy need `needed_bytes`.
    DiskFloor {
        free_bytes: u64,
        needed_bytes: u64,
    },
    InvalidDiskFloor,
    SizeLimit {
        limit_bytes: u64,
    },
    Incomplete,
    Invalid,
}

impl std::fmt::Display for CopyError {
    /// The journal receives a reason without URLs, paths, or payloads.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(reason) => write!(f, "{reason:?}"),
            reason => write!(f, "{reason:?}"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyInfo {
    version: u8,
    pub commit: String,
    pulled_at_unix: u64,
}

impl CopyInfo {
    /// Age in seconds from successful download, clamped for clock adjustments.
    pub fn age(&self, now: u64) -> u64 {
        now.saturating_sub(self.pulled_at_unix)
    }
}

/// Fetch one complete snapshot, reserving the configured or default disk floor.
pub fn refresh(
    client: &Http,
    directory: &Path,
    now: impl Fn() -> u64,
) -> Result<CopyInfo, CopyError> {
    let floor = match env::var("OG_MEMORY_SNAPSHOT_MIN_FREE_BYTES") {
        Ok(value) => Some(value.parse().map_err(|_| CopyError::InvalidDiskFloor)?),
        Err(VarError::NotPresent) => None,
        Err(VarError::NotUnicode(_)) => return Err(CopyError::InvalidDiskFloor),
    };
    pull(
        directory,
        now,
        |directory, need| available(directory, floor, need),
        || client.graph_baseline().map_err(CopyError::Transport),
    )
}

/// Return the room above the disk floor, or both figures when `need` bytes do not fit.
fn available(directory: &Path, floor: Option<NonZeroU64>, need: u64) -> Result<u64, CopyError> {
    let space = disk_space(directory).map_err(|_| CopyError::Storage)?;
    room(space.total, space.free, floor, need)
}

/// Room above the disk floor on a filesystem of this size, if `need` bytes of it fit.
fn room(total: u64, free: u64, floor: Option<NonZeroU64>, need: u64) -> Result<u64, CopyError> {
    // Not the cleaner's share of the disk: the copy is a few MB (at most MAX_BYTES).
    let floor = floor.map_or_else(
        || Thresholds::default().alarm_free_bytes.min(total / 10),
        NonZeroU64::get,
    );
    free.checked_sub(floor)
        .filter(|bytes| *bytes >= need)
        .ok_or(CopyError::DiskFloor {
            free_bytes: free,
            needed_bytes: floor.saturating_add(need),
        })
}

/// Serialize pulls on this host and publish only a complete, bounded response.
fn pull<R: Read>(
    directory: &Path,
    now: impl Fn() -> u64,
    capacity: impl Fn(&Path, u64) -> Result<u64, CopyError>,
    download: impl FnOnce() -> Result<R, CopyError>,
) -> Result<CopyInfo, CopyError> {
    ensure_private_dir(directory).map_err(|_| CopyError::Storage)?;
    let _lock = lockfile::try_lock(&directory.join("graph-copy.lock"))
        .map_err(|_| CopyError::Storage)?
        .ok_or(CopyError::InProgress)?;
    let budget = |room: u64| MAX_BYTES.min(room.saturating_sub(MAX_HEADER));
    let mut limit = budget(capacity(directory, MAX_HEADER + 1)?);
    let mut bytes = Vec::new();
    let mut body = download()?;
    loop {
        (&mut body)
            .take(limit + 1 - bytes.len() as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| CopyError::Incomplete)?;
        let read = bytes.len() as u64;
        if read <= limit {
            break;
        }
        // Below the copy cap the disk set the limit: a full disk is refused with its figures,
        // and room freed during the download lets the pull go on.
        let next = if limit < MAX_BYTES {
            budget(capacity(directory, MAX_HEADER + read)?)
        } else {
            limit
        };
        if next < read {
            return Err(CopyError::SizeLimit { limit_bytes: limit });
        }
        limit = next;
    }
    let (commit, _, _) = parse_baseline(&bytes, None)?;
    let info = CopyInfo {
        version: 1,
        commit,
        pulled_at_unix: now(),
    };
    let mut output = serde_json::to_vec(&info).map_err(|_| CopyError::Invalid)?;
    output.push(b'\n');
    output.append(&mut bytes);
    capacity(directory, output.len() as u64)?;
    atomic_write_private(&directory.join(FILE), &output).map_err(|_| CopyError::Storage)?;
    Ok(info)
}

type MemoryRows = (String, Vec<Value>, Vec<Value>);

/// Verify the baseline trailer and collect only rows that belong to the caller's scope.
fn parse_baseline(bytes: &[u8], project: Option<&str>) -> Result<MemoryRows, CopyError> {
    let mut commit = None;
    let mut records = Vec::new();
    let mut states = Vec::new();
    if bytes.last() != Some(&b'\n') {
        return Err(CopyError::Incomplete);
    }
    for line in bytes[..bytes.len() - 1].split(|b| *b == b'\n') {
        if commit.is_some() {
            return Err(CopyError::Invalid);
        }
        let mut row: Value = serde_json::from_slice(line).map_err(|_| CopyError::Invalid)?;
        if let Some(baseline) = row.get("baseline") {
            commit = Some(
                baseline["snapshot_commit_id"]
                    .as_str()
                    .filter(|id| valid_commit(id))
                    .ok_or(CopyError::Invalid)?
                    .to_owned(),
            );
            if !baseline["resume_cursor"]
                .as_str()
                .is_some_and(|cursor| !cursor.is_empty())
            {
                return Err(CopyError::Invalid);
            }
        } else if row["type"].is_string() || row["edge"].is_string() {
            if project.is_some_and(|p| row["data"]["project"] == p) {
                match row["type"].as_str() {
                    Some("MemoryRecord") => records.push(row["data"].take()),
                    Some("MemorySavedState") => states.push(row["data"].take()),
                    _ => (),
                }
            }
        } else {
            return Err(CopyError::Invalid);
        }
    }
    Ok((commit.ok_or(CopyError::Incomplete)?, records, states))
}

/// Keep opaque commit IDs on one diagnostic line, including dotted history block IDs.
fn valid_commit(commit: &str) -> bool {
    !commit.is_empty()
        && commit.len() <= 128
        && commit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Open a private bounded copy and read its versioned metadata prefix.
fn open(directory: &Path) -> Result<Option<(CopyInfo, BufReader<File>)>, CopyError> {
    let file = match File::open(directory.join(FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(CopyError::Storage),
    };
    let metadata = file.metadata().map_err(|_| CopyError::Storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o777 != 0o600 {
            return Err(CopyError::Invalid);
        }
    }
    if !metadata.is_file() || metadata.len() > MAX_BYTES + MAX_HEADER {
        return Err(CopyError::Invalid);
    }
    let mut reader = BufReader::new(file);
    let mut header = Vec::new();
    (&mut reader)
        .take(MAX_HEADER)
        .read_until(b'\n', &mut header)
        .map_err(|_| CopyError::Storage)?;
    let info: CopyInfo = serde_json::from_slice(&header).map_err(|_| CopyError::Invalid)?;
    if info.version != 1 || header.last() != Some(&b'\n') || !valid_commit(&info.commit) {
        return Err(CopyError::Invalid);
    }
    Ok(Some((info, reader)))
}

/// Read copy metadata for a local doctor check.
pub fn doctor(directory: &Path) -> Result<Option<CopyInfo>, CopyError> {
    Ok(open(directory)?.map(|(info, _)| info))
}

/// Read a scoped snapshot through the same verified companion mapping as HTTP recall.
pub(crate) fn load(directory: &Path, project: &str, now: u64) -> Result<(Snapshot, u64), Error> {
    let (info, reader) = open(directory)
        .map_err(|_| Error::Unverified)?
        .ok_or(Error::Outage)?;
    let mut bytes = Vec::new();
    reader
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unverified)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Error::Unverified);
    }
    let (commit, records, states) =
        parse_baseline(&bytes, Some(project)).map_err(|_| Error::Unverified)?;
    if commit != info.commit {
        return Err(Error::Unverified);
    }
    let snapshot =
        http::recall::decode(project, &commit, &records, &states).map_err(|_| Error::Unverified)?;
    Ok((snapshot, info.age(now)))
}

/// Retain CLI stdin after validation and a central outage for explicit operator replay.
pub fn retain_unsynced(directory: &Path, bytes: &[u8]) -> io::Result<()> {
    let hash = Sha256::digest(bytes);
    atomic_write_private(
        &directory.join("unsynced").join(format!("{hash:x}.json")),
        bytes,
    )
}

#[cfg(all(test, unix))]
#[path = "local_copy_tests.rs"]
mod tests;
