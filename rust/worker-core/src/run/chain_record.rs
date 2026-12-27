//! Versioned, private step receipts shared by the participants in a writer run.
use super::{record, record_file, record_io};
use chrono::{DateTime, Utc};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

pub const SCHEMA: u32 = 1;
const MAX_BYTES: u64 = 32 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Item {
    pub key: String,
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Common {
    pub schema: u32,
    pub batch_id: String,
    pub writer_run_id: String,
    pub repository: String,
    pub items: Vec<Item>,
    pub time: DateTime<Utc>,
    pub attempt: u64,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Receipt<T> {
    #[serde(flatten)]
    pub common: Common,
    #[serde(flatten)]
    pub detail: T,
}

/// Payloads name their single file and the states from which consumers may proceed.
pub trait Step: Serialize + DeserializeOwned + PartialEq {
    const FILE: &'static str;
    const GOOD: &'static [&'static str];

    /// Check the payload's binding to the ordered roster where that binding is required.
    fn valid(&self, _: &Common) -> bool {
        true
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Pick {
    pub wish: Value,
    pub card_digest: String,
    pub brief_digest: String,
    pub created: DateTime<Utc>,
    pub expires: DateTime<Utc>,
    pub start_given_by: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Admission {
    pub claimant: String,
    pub epochs: BTreeMap<String, u64>,
    pub computer: String,
    pub branch: String,
    pub base_commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_head: Option<String>,
}

impl Step for Admission {
    const FILE: &'static str = "admission.json";
    const GOOD: &'static [&'static str] = &["admitted"];

    fn valid(&self, common: &Common) -> bool {
        nonblank(&self.claimant)
            && nonblank(&self.computer)
            && self
                .branch
                .strip_prefix("refs/heads/")
                .is_some_and(nonblank)
            && commit_id(&self.base_commit)
            && self
                .reserved_head
                .as_ref()
                .is_none_or(|head| head == &self.base_commit)
            && self.epochs.len() == common.items.len()
            && common
                .items
                .iter()
                .all(|item| self.epochs.get(&item.key).is_some_and(|epoch| *epoch > 0))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Write {
    pub head: String,
    pub basis: Value,
    pub gates: Vec<Value>,
    pub check_stamp: String,
    pub saved_step: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Vote {
    pub head: String,
    pub basis: Value,
    pub writer_families: Vec<String>,
    pub seats: Vec<Seat>,
    pub waiting: Vec<WaitingSeat>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Seat {
    pub computer: String,
    pub run_id: String,
    pub served_family: String,
    pub served_model: String,
    pub from: String,
    pub through: String,
    pub verdict: String,
    pub high: u64,
    pub med: u64,
    pub low: u64,
    pub guarded_paths: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WaitingSeat {
    pub seat: String,
    pub reason: String,
    pub next_try: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Landing {
    pub number: u64,
    pub reviewed_head: String,
    pub merge_run_id: Option<String>,
    pub merge_commit: Option<String>,
    pub merge_time: Option<DateTime<Utc>>,
    pub since: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LandingQueue {
    #[serde(flatten)]
    pub landing: Landing,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Install {
    pub entries: Vec<Activation>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Activation {
    pub computer: String,
    pub contains_merge_commit: bool,
    pub activation: String,
    pub revision: String,
    pub acceptance_digest: String,
    pub answers: BTreeMap<String, GoalAnswer>,
    pub watch_start: DateTime<Utc>,
    pub watch_end: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalAnswer {
    Passed,
    Failed,
    Unclear,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Outcome {
    pub missing_goals: Vec<String>,
    pub proofs: BTreeMap<String, Proof>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Proof {
    pub line: String,
    pub reference: String,
}

macro_rules! step {
    ($kind:ty, $file:literal, $($good:literal),+ $(,)?) => {
        impl Step for $kind {
            const FILE: &'static str = $file;
            const GOOD: &'static [&'static str] = &[$($good),+];
        }
    };
}

step!(Pick, "pick.json", "picked");
step!(Write, "write.json", "saved", "checked");
impl Step for Vote {
    const FILE: &'static str = "vote.json";
    const GOOD: &'static [&'static str] = &["accepted"];

    /// Bind every completed seat and wait to the same full review range.
    fn valid(&self, common: &Common) -> bool {
        let base = self.basis["base"].as_str();
        let mut families = BTreeSet::new();
        commit_id(&self.head)
            && base.is_some_and(|base| commit_id(base) && base != self.head)
            && self.basis["head"] == self.head
            && !self.writer_families.is_empty()
            && self.writer_families.iter().all(|family| nonblank(family))
            && self.seats.len() <= 2
            && self.seats.iter().all(|seat| {
                nonblank(&seat.computer)
                    && record::valid_run_id(&seat.run_id)
                    && nonblank(&seat.served_family)
                    && nonblank(&seat.served_model)
                    && !self.writer_families.contains(&seat.served_family)
                    && families.insert(&seat.served_family)
                    && Some(seat.from.as_str()) == base
                    && seat.through == self.head
                    && matches!(seat.verdict.as_str(), "ACCEPT" | "REQUEST_CHANGES")
            })
            && match common.state.as_str() {
                "accepted" => {
                    !self.seats.is_empty()
                        && self.waiting.is_empty()
                        && self
                            .seats
                            .iter()
                            .all(|seat| seat.verdict == "ACCEPT" && seat.high == 0)
                }
                "request_changes" => {
                    self.waiting.is_empty()
                        && self
                            .seats
                            .iter()
                            .any(|seat| seat.verdict == "REQUEST_CHANGES")
                }
                "waiting" => {
                    !self.waiting.is_empty()
                        && self
                            .waiting
                            .iter()
                            .all(|seat| nonblank(&seat.seat) && nonblank(&seat.reason))
                }
                _ => false,
            }
    }
}
impl Step for Landing {
    const FILE: &'static str = "landing.json";
    const GOOD: &'static [&'static str] = &["handed over"];

    fn valid(&self, _: &Common) -> bool {
        self.number > 0 && commit_id(&self.reviewed_head)
    }
}

impl Step for LandingQueue {
    const FILE: &'static str = "landing-queue.json";
    const GOOD: &'static [&'static str] = &["queued", "merged"];

    fn valid(&self, common: &Common) -> bool {
        self.landing.valid(common)
            && (common.state != "merged"
                || self.landing.merge_commit.as_deref().is_some_and(commit_id)
                    && self
                        .landing
                        .merge_run_id
                        .as_deref()
                        .is_some_and(record::valid_run_id)
                    && self.landing.merge_time.is_some())
    }
}
step!(Install, "install.json", "installed");
step!(Outcome, "outcome.json", "merged", "installed", "done");

/// A required text field cannot be empty or carry controls.
fn nonblank(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

/// A chain commit pin is a full lowercase Git object ID.
fn commit_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// A chain record is unreadable if its schema, binding or required fields are invalid.
fn validate<T: Step>(receipt: &Receipt<T>, run: &str) -> io::Result<()> {
    let row = &receipt.common;
    let slug = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
    };
    let repo = row
        .repository
        .split_once('/')
        .is_some_and(|(owner, name)| slug(owner) && slug(name));
    let mut unique = BTreeSet::new();
    let items = !row.items.is_empty()
        && row.items.iter().all(|item| {
            record::valid_item_key(&item.key)
                && nonblank(&item.revision)
                && unique.insert(&item.key)
        });
    if row.schema != SCHEMA
        || row.writer_run_id != run
        || !record::valid_run_id(run)
        || !nonblank(&row.batch_id)
        || row.attempt == 0
        || !repo
        || !items
        || !nonblank(&row.state)
        || (!T::GOOD.contains(&row.state.as_str()) && !row.reason.as_deref().is_some_and(nonblank))
        || !receipt.detail.valid(row)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid chain {}", T::FILE),
        ));
    }
    Ok(())
}

/// Resolve a chain file using the run directory shared by every step producer.
fn directory(state: &Path, run: &str) -> io::Result<PathBuf> {
    let dir = record::run_dir(state, run)
        .map_err(io::Error::other)?
        .join("chain");
    if let Ok(meta) = fs::symlink_metadata(&dir) {
        if !meta.is_dir() {
            return Err(io::Error::other("chain path is not a directory"));
        }
    }
    Ok(dir)
}

/// Read one bounded receipt. An invalid file never counts as a missing or complete step.
pub fn read<T: Step>(state: &Path, run: &str) -> io::Result<Option<Receipt<T>>> {
    read_receipt(state, run, None)
}

/// Read a local receipt or require the named provenance recorded by the daemon.
pub fn read_bound<T: Step>(
    state: &Path,
    run: &str,
    fetched_owner: Option<&str>,
) -> io::Result<Option<Receipt<T>>> {
    read_receipt(state, run, Some(fetched_owner))
}

/// Parse the same bounded bytes for both the typed receipt and optional owner check.
fn read_receipt<T: Step>(
    state: &Path,
    run: &str,
    owner: Option<Option<&str>>,
) -> io::Result<Option<Receipt<T>>> {
    use std::io::Read;
    let path = directory(state, run)?.join(T::FILE);
    let file = match record_file::open_record(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("chain record exceeds size limit"));
    }
    if let Some(expected) = owner {
        let value: Value = serde_json::from_slice(&bytes)?;
        let mismatch = match expected {
            Some(host) => value["fetched_from"].as_str() != Some(host),
            None => value.get("fetched_from").is_some(),
        };
        if mismatch {
            return Err(io::Error::other("chain receipt owner unverified"));
        }
    }
    let row = serde_json::from_slice(&bytes)?;
    validate(&row, run)?;
    Ok(Some(row))
}

/// Read an owner-bound vote, checking any head already observed on the writer record.
pub fn review_vote(state: &Path, writer: &Value) -> io::Result<Option<Receipt<Vote>>> {
    read_vote(state, writer, |vote: &Vote| &vote.head)
}

/// Apply the writer and head binding to a vote payload that carries additional evidence.
fn read_vote<T: Step>(
    state: &Path,
    writer: &Value,
    vote_head: impl Fn(&T) -> &str,
) -> io::Result<Option<Receipt<T>>> {
    let run = writer["run_id"]
        .as_str()
        .ok_or_else(|| io::Error::other("writer run id is missing"))?;
    let owner = if super::review_signal::is_origin_copy(writer) {
        Some(
            writer["host"]
                .as_str()
                .filter(|host| nonblank(host))
                .ok_or_else(|| io::Error::other("writer run owner is missing"))?,
        )
    } else {
        None
    };
    let vote = read_bound::<T>(state, run, owner)?;
    let head = writer["final_head"]
        .as_str()
        .or(writer["head_sha"].as_str());
    if vote.as_ref().is_some_and(|vote| match head {
        Some(head) => vote_head(&vote.detail) != head,
        None => owner.is_none(),
    }) {
        return Err(io::Error::other("chain vote names another head"));
    }
    Ok(vote)
}

#[path = "chain_record_vote.rs"]
mod vote_evidence;
pub use vote_evidence::{is_batch_seat, review_vote_evidence, VoteEvidence, Witness};

/// Publish an entire receipt once. Changes require exactly the next attempt for this run.
pub fn write<T: Step>(state: &Path, receipt: &Receipt<T>) -> io::Result<()> {
    let run = &receipt.common.writer_run_id;
    validate(receipt, run)?;
    let dir = directory(state, run)?;
    record_io::ensure_private_dir(&dir)?;
    let _lock = crate::lockfile::lock_for(&dir.join("lock"), Duration::from_secs(3))
        .map_err(io::Error::other)?;
    let attempt = if let Some(previous) = read_bound::<T>(state, run, None)? {
        if &previous == receipt {
            return Ok(());
        }
        if previous.common.batch_id != receipt.common.batch_id
            || previous.common.repository != receipt.common.repository
            || previous.common.items != receipt.common.items
        {
            return Err(io::Error::other("chain receipt identity changed"));
        }
        previous
            .common
            .attempt
            .checked_add(1)
            .ok_or_else(|| io::Error::other("chain attempt overflow"))?
    } else {
        1
    };
    if receipt.common.attempt != attempt {
        return Err(io::Error::other("chain receipt needs the next attempt"));
    }
    let bytes = serde_json::to_vec(receipt)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("chain record exceeds size limit"));
    }
    record_io::atomic_write_private_in_existing_dir(&dir.join(T::FILE), &bytes)?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    super::lifecycle::chain_changed(state, run)?;
    Ok(())
}

#[path = "chain_record_transport.rs"]
mod transport;
pub use transport::{import, owned};

#[cfg(test)]
#[path = "chain_record_tests.rs"]
mod tests;
