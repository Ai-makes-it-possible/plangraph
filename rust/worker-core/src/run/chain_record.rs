//! The versioned receipts in a writer's run directory.
use super::{
    record::{valid_item_key, valid_run_id},
    record_file::{open_record, ReadError},
    record_io::{atomic_write_private_in_existing_dir, ensure_private_dir},
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

mod fields;
pub use fields::*;

const MAX_BYTES: u64 = 128 * 1024;

/// The file identifies its producer and therefore the evidence payload to decode.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Step {
    Pick,
    Admission,
    Write,
    Vote,
    Landing,
    LandingQueue,
    Install,
    Outcome,
}

impl Step {
    pub const ALL: [Self; 8] = [
        Self::Pick,
        Self::Admission,
        Self::Write,
        Self::Vote,
        Self::Landing,
        Self::LandingQueue,
        Self::Install,
        Self::Outcome,
    ];

    /// File name within the run's chain directory.
    pub const fn file(self) -> &'static str {
        match self {
            Self::Pick => "pick.json",
            Self::Admission => "admission.json",
            Self::Write => "write.json",
            Self::Vote => "vote.json",
            Self::Landing => "landing.json",
            Self::LandingQueue => "landing-queue.json",
            Self::Install => "install.json",
            Self::Outcome => "outcome.json",
        }
    }

    /// These files belong to the controller, even in a remote writer's run directory.
    pub const fn controller_owned(self) -> bool {
        matches!(self, Self::LandingQueue | Self::Outcome)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChainRecord {
    #[serde(flatten)]
    pub header: Header,
    #[serde(flatten)]
    pub evidence: Evidence,
}

impl ChainRecord {
    /// Decode the full schema for the named file, including fields that are not on the page.
    pub fn decode(step: Step, value: Value) -> Result<Self, ReadError> {
        let parse = |_| ReadError::Invalid;
        let header = serde_json::from_value(value.clone()).map_err(parse)?;
        let evidence = match step {
            Step::Pick => Evidence::Pick(serde_json::from_value(value).map_err(parse)?),
            Step::Admission => Evidence::Admission(serde_json::from_value(value).map_err(parse)?),
            Step::Write => Evidence::Write(serde_json::from_value(value).map_err(parse)?),
            Step::Vote => Evidence::Vote(serde_json::from_value(value).map_err(parse)?),
            Step::Landing | Step::LandingQueue => {
                Evidence::Landing(serde_json::from_value(value).map_err(parse)?)
            }
            Step::Install => Evidence::Install(serde_json::from_value(value).map_err(parse)?),
            Step::Outcome => Evidence::Outcome(serde_json::from_value(value).map_err(parse)?),
        };
        let record = Self { header, evidence };
        record
            .valid(step)
            .then_some(record)
            .ok_or(ReadError::Invalid)
    }

    /// Every receipt must identify the same writer and item revisions as the rest of its chain.
    pub fn same_chain(&self, other: &Self) -> bool {
        let (a, b) = (&self.header, &other.header);
        a.batch_id == b.batch_id
            && a.writer_run_id == b.writer_run_id
            && a.repository == b.repository
            && a.items == b.items
    }

    /// Validate the header and the evidence needed for its declared state.
    fn valid(&self, step: Step) -> bool {
        let h = &self.header;
        h.schema == 1
            && h.attempt > 0
            && valid_run_id(&h.writer_run_id)
            && label(&h.batch_id, 128)
            && valid_repo(&h.repository)
            && utc(&h.time).is_some()
            && !h.items.is_empty()
            && h.items.len() <= super::record::MAX_ITEM_KEYS
            && h.items.iter().enumerate().all(|(i, item)| {
                valid_item_key(&item.key) && !h.items[..i].iter().any(|prior| prior.key == item.key)
            })
            && (h.state.good() && step != Step::Pick
                || h.state == State::Released && h.reason.is_none()
                || h.reason.as_ref().is_some_and(|s| !s.trim().is_empty()))
            && self.evidence.valid(step, h.state)
    }
}

/// Parse a timestamp in UTC, with an explicit zero offset.
pub fn utc(text: &str) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    (at.offset().local_minus_utc() == 0).then(|| at.timestamp())
}

/// Recognize a label safe for identity and path segments.
pub fn label(text: &str, limit: usize) -> bool {
    (1..=limit).contains(&text.len())
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// GitHub repository identity, without a host, path traversal or extra components.
fn valid_repo(text: &str) -> bool {
    text.split_once('/')
        .is_some_and(|(owner, name)| label(owner, 100) && label(name, 100))
}

/// Accept an existing real directory. Creating it is reserved for the producer.
fn directory(path: &Path, create: bool) -> io::Result<PathBuf> {
    if create {
        ensure_private_dir(path)?;
    }
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::other("chain path is not a directory"));
    }
    Ok(path.to_owned())
}

/// Read one bounded, regular receipt without following a linked run or chain directory.
pub fn read(run: &Path, step: Step) -> Result<ChainRecord, ReadError> {
    read_file(run, step, None)
}

/// Require the digest recorded by the owner transport before using a mirrored file.
pub fn read_fetched(run: &Path, step: Step, digest: &str) -> Result<ChainRecord, ReadError> {
    if step.controller_owned() {
        return Err(ReadError::Invalid);
    }
    read_file(run, step, Some(digest))
}

/// Use one descriptor for both digest verification and decoding.
fn read_file(run: &Path, step: Step, digest: Option<&str>) -> Result<ChainRecord, ReadError> {
    let read_bytes = || -> io::Result<Vec<u8>> {
        directory(run, false)?;
        let path = directory(&run.join("chain"), false)?.join(step.file());
        let mut bytes = Vec::new();
        open_record(&path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read_bytes().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => ReadError::Missing,
        _ => ReadError::Invalid,
    })?;
    if bytes.len() as u64 > MAX_BYTES
        || digest.is_some_and(|digest| format!("{:x}", Sha256::digest(&bytes)) != digest)
    {
        return Err(ReadError::Invalid);
    }
    let value = serde_json::from_slice(&bytes).map_err(|_| ReadError::Invalid)?;
    let record = ChainRecord::decode(step, value)?;
    if run.file_name().and_then(|name| name.to_str()) != Some(&record.header.writer_run_id) {
        return Err(ReadError::Invalid);
    }
    Ok(record)
}

/// Publish privately once per attempt. An identical replay leaves the file and its time intact.
pub fn write(run: &Path, step: Step, record: &ChainRecord) -> io::Result<bool> {
    if !record.valid(step)
        || run.file_name().and_then(|name| name.to_str()) != Some(&record.header.writer_run_id)
    {
        return Err(io::Error::other("invalid chain receipt"));
    }
    directory(run, true)?;
    let chain = directory(&run.join("chain"), true)?;
    let path = chain.join(step.file());
    let _held = crate::lockfile::lock_for(
        &path.with_extension("lock"),
        std::time::Duration::from_secs(2),
    )
    .map_err(io::Error::other)?;
    match read(run, step) {
        Ok(previous) if previous == *record => return Ok(false),
        Ok(previous)
            if previous.same_chain(record)
                && previous.header.attempt.checked_add(1) == Some(record.header.attempt) => {}
        Err(ReadError::Missing) if record.header.attempt == 1 => {}
        _ => {
            return Err(io::Error::other(
                "chain receipt requires the next attempt of the same run",
            ))
        }
    }
    let bytes = serde_json::to_vec(record)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("chain receipt exceeds its size limit"));
    }
    atomic_write_private_in_existing_dir(&path, &bytes)?;
    Ok(true)
}

#[cfg(test)]
#[path = "chain_record_tests.rs"]
mod tests;
