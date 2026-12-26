//! Typed records owned by the programs that advance a writer's batch.
use super::{
    record::{run_dir, valid_item_key, valid_run_id},
    record_file::{self, ReadError},
    record_io::{atomic_write_private, ensure_private_dir},
};
use crate::{lockfile::lock_private, redact::redact};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

mod install;
mod steps;
pub use install::{Answer, GoalAnswers, Install, InstallEntry, Observation};
pub use steps::{
    Admission, Landing, LandingQueue, Outcome, OutcomeEntry, Pick, ProofLine, Seat, Vote,
    WaitingSeat, Write,
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ItemRevision {
    pub key: String,
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Common {
    pub schema: u32,
    pub attempt: u64,
    pub batch_id: String,
    pub writer_run_id: String,
    pub repository: String,
    pub items: Vec<ItemRevision>,
    pub time: String,
    pub state: String,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChainRecord<T> {
    #[serde(flatten)]
    pub common: Common,
    #[serde(flatten)]
    pub step: T,
}

/// The step defines its filename and validates its own part of the chain record.
pub trait Step: DeserializeOwned + Serialize + Eq {
    const FILE: &'static str;

    /// Check the state-specific fields before using or publishing a record.
    fn valid(&self, common: &Common) -> bool;
}

impl<T: Step> ChainRecord<T> {
    /// Read a locally owned or authenticated daemon-fetched step from a specific writer run.
    pub fn read(state: &Path, writer: &str) -> io::Result<Self> {
        Self::read_at(&chain_dir(state, writer)?.join(T::FILE), writer)
    }

    /// Publish an entire new attempt, or leave the file alone on an exact retry.
    pub fn write(&self, state: &Path) -> io::Result<bool> {
        let writer = &self.common.writer_run_id;
        ChainWriter::lock(state, writer)?.write(self)
    }
}

/// Exclusive access to the chain while a reader decides what to publish.
pub struct ChainWriter {
    dir: PathBuf,
    writer: String,
    _lock: crate::lockfile::LockGuard,
}

impl ChainWriter {
    /// Pin the run and hold its writer lock until the transaction finishes.
    pub fn lock(state: &Path, writer: &str) -> io::Result<Self> {
        let dir = chain_dir(state, writer)?;
        if !dir.parent().is_some_and(|run| run.is_dir()) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "writer run is absent",
            ));
        }
        ensure_private_dir(&dir)?;
        private_chain_dir(&dir)?;
        let lock =
            lock_private(&dir.join(".write.lock"), Duration::ZERO).map_err(io::Error::other)?;
        Ok(Self {
            dir,
            writer: writer.into(),
            _lock: lock,
        })
    }

    /// Read the version held stable by this writer lock.
    pub fn read<T: Step>(&self) -> io::Result<ChainRecord<T>> {
        ChainRecord::read_at(&self.dir.join(T::FILE), &self.writer)
    }

    /// Publish a complete next attempt while retaining the lock.
    pub fn write<T: Step>(&self, record: &ChainRecord<T>) -> io::Result<bool> {
        record.validate(&self.writer)?;
        let path = self.dir.join(T::FILE);
        match self.read::<T>() {
            Ok(prior) if prior == *record => return Ok(false),
            Ok(prior)
                if prior.common.attempt.checked_add(1) == Some(record.common.attempt)
                    && prior.common.batch_id == record.common.batch_id
                    && prior.common.repository == record.common.repository
                    && prior.common.items.iter().map(|item| &item.key).eq(record
                        .common
                        .items
                        .iter()
                        .map(|item| &item.key)) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound && record.common.attempt == 1 => {
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {
                return Err(io::Error::other(
                    "record requires the next attempt of this batch",
                ))
            }
        }
        let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
        if bytes.len() as u64 > record_file::MAX_RECORD_BYTES {
            return Err(io::Error::other("chain record exceeds size limit"));
        }
        atomic_write_private(&path, &bytes)?;
        Ok(true)
    }
}

impl<T: Step> ChainRecord<T> {
    /// Bound the read and require a complete, correctly bound record.
    fn read_at(path: &Path, writer: &str) -> io::Result<Self> {
        let bytes = record_file::read_bytes(path).map_err(|error| match error {
            ReadError::Missing => io::Error::new(io::ErrorKind::NotFound, "chain record is absent"),
            ReadError::Invalid => io::Error::other("chain record is unreadable"),
        })?;
        let value: Self = serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::other("chain record is unreadable"))?;
        value.validate(writer)?;
        Ok(value)
    }

    /// Prevent mismatched run IDs, future schemas and incomplete records from proving anything.
    fn validate(&self, writer: &str) -> io::Result<()> {
        let common = &self.common;
        let mut keys = BTreeSet::new();
        let valid = common.schema == 1
            && common.attempt != 0
            && valid_run_id(writer)
            && writer == common.writer_run_id
            && id(&common.batch_id)
            && common
                .repository
                .split_once('/')
                .is_some_and(|(owner, name)| id(owner) && id(name))
            && common.time.ends_with('Z')
            && chrono::DateTime::parse_from_rfc3339(&common.time).is_ok()
            && id(&common.state.replace(' ', "_"))
            && common.reason.as_deref().is_none_or(words)
            && !common.items.is_empty()
            && common.items.iter().all(|item| {
                valid_item_key(&item.key) && object_id(&item.revision) && keys.insert(&item.key)
            })
            && self.step.valid(common);
        valid
            .then_some(())
            .ok_or_else(|| io::Error::other("invalid chain record"))
    }
}

/// Locate the canonical chain directory and reject links at the directory boundary.
fn chain_dir(state: &Path, writer: &str) -> io::Result<PathBuf> {
    let dir = run_dir(state, writer)
        .map_err(io::Error::other)?
        .join("chain");
    match private_chain_dir(&dir) {
        Ok(()) => Ok(dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(dir),
        Err(error) => Err(error),
    }
}

/// A chain directory belongs to the private run store.
fn private_chain_dir(dir: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::other("invalid chain directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("chain directory is not private"));
        }
    }
    Ok(())
}

/// A record identifier is a nonempty portable name.
fn id(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['.', '-'])
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// An exact Git revision, in either supported hash format.
fn object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Keep explanation fields bounded and clear of credential-shaped data.
fn words(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 8192 && redact(value) == value
}
