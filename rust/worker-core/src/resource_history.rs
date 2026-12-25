//! Bounded controller history of observations already made by the inventory collector.

use crate::{lockfile, run::record_io::atomic_write_private};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
    time::Duration,
};

pub const FILE: &str = "resource-history.json";
pub const SLOT: i64 = 300;
pub const HOUR: i64 = 3600;
pub const DAY: i64 = HOUR * 24;
const STORE_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Host {
    pub cpu: Option<f64>,
    pub memory: Option<f64>,
    pub disks: BTreeMap<String, f64>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Frame {
    pub at: i64,
    pub hosts: BTreeMap<String, Host>,
}

impl Frame {
    /// Read only fresh contacts, before the collector restores unreachable hosts' old readings.
    pub fn capture(at: i64, fleet: &Value) -> Self {
        let hosts = fleet["hosts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                row["last_contact_at"].as_str()?;
                let host = row["host"].as_str()?;
                let disks = row["disks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|disk| {
                        Some((disk["name"].as_str()?.into(), number(&disk["used_gb"])?))
                    })
                    .collect();
                Some((
                    host.into(),
                    Host {
                        cpu: number(&row["resources"]["cores"]["used"]),
                        memory: number(&row["resources"]["memory_gb"]["used"]),
                        disks,
                    },
                ))
            })
            .collect();
        Self { at, hosts }
    }
}

/// Keep finite nonnegative measurements, including a real zero.
fn number(number: &Value) -> Option<f64> {
    number.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

/// Read one atomically replaced version without allocating past the store budget.
pub fn read(path: &Path) -> io::Result<Vec<Frame>> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("resource history is not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(STORE_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > STORE_LIMIT {
        return Err(io::Error::other("resource history exceeds its size limit"));
    }
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

/// Keep the whole recent week, then the latest frame of each older UTC hour.
fn retained(mut frames: Vec<Frame>, now: i64) -> Vec<Frame> {
    frames.sort_by_key(|frame| frame.at);
    frames.reverse();
    frames.retain(|frame| frame.at >= now - 30 * DAY);
    let mut last_old_hour = None;
    frames.retain(|frame| {
        frame.at >= now - 7 * DAY || {
            let hour = frame.at.div_euclid(HOUR);
            last_old_hour.replace(hour) != Some(hour)
        }
    });
    frames.reverse();
    frames
}

/// Drop oldest frames first when there are more measurements than the byte budget can hold.
fn encode(mut frames: Vec<Frame>) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(&frames)?;
    if bytes.len() as u64 <= STORE_LIMIT {
        return Ok(bytes);
    }
    let mut excess = bytes.len() as u64 - STORE_LIMIT;
    let mut drop_count = 0;
    for frame in &frames {
        excess = excess.saturating_sub(serde_json::to_vec(frame)?.len() as u64 + 1);
        drop_count += 1;
        if excess == 0 {
            break;
        }
    }
    if drop_count == frames.len() {
        return Err(io::Error::other("resource frame exceeds its size limit"));
    }
    frames.drain(..drop_count);
    bytes = serde_json::to_vec(&frames)?;
    Ok(bytes)
}

/// Append one frame under a private writer lock; the last complete file survives a failed append.
pub fn record(path: &Path, frame: Frame) -> io::Result<()> {
    let _lock = lockfile::lock_private(&path.with_extension("lock"), Duration::from_secs(5))
        .map_err(io::Error::other)?;
    discard_interrupted_writes(path)?;
    let mut frames = match read(path) {
        Ok(frames) => frames,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    let now = frames.last().map_or(frame.at, |last| last.at.max(frame.at));
    frames.push(frame);
    atomic_write_private(path, &encode(retained(frames, now))?)
}

/// Reclaim a prior atomic writer's abandoned temporary file while holding the same writer lock.
fn discard_interrupted_writes(path: &Path) -> io::Result<()> {
    let Some((parent, name)) = path
        .parent()
        .zip(path.file_name().and_then(|name| name.to_str()))
    else {
        return Ok(());
    };
    let prefix = format!(".{name}-");
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix(&prefix)) else {
            continue;
        };
        if suffix.len() == 16
            && suffix.bytes().all(|c| c.is_ascii_hexdigit())
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
