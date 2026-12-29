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
    /// Keys whose recorded epochs this launch acquired. Older receipts prove no ownership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_claimed: Option<BTreeSet<String>>,
    /// Identifies retries of the same card and brief when the caller supplied no batch ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implicit_launch: Option<String>,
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
            && self
                .launch_claimed
                .as_ref()
                .is_none_or(|keys| keys.iter().all(|key| self.epochs.contains_key(key)))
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
    pub seats: Vec<Seat>,
    pub waiting: Vec<WaitingSeat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writer_families: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub witnesses: BTreeMap<String, Witness>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Seat {
    pub computer: String,
    pub run_id: String,
    pub served_family: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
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

/// Exact-head CI evidence from an Actions attempt or directly from required checks.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum LandingCi {
    Workflow {
        run: u64,
        attempt: u32,
    },
    Checks {
        checks: Vec<crate::github_checks::CheckEvidence>,
    },
}

impl LandingCi {
    pub fn valid_for(&self, green: bool) -> bool {
        match self {
            Self::Workflow { run, attempt } => *run > 0 && *attempt > 0,
            Self::Checks { checks } => {
                !checks.is_empty() && checks.iter().all(|check| check.valid_for(green))
            }
        }
    }

    /// Keep the workflow attempt fields readable in existing batch checkpoints.
    pub fn step_fields(
        &self,
    ) -> (
        Option<u64>,
        Option<u32>,
        Option<&[crate::github_checks::CheckEvidence]>,
    ) {
        match self {
            Self::Workflow { run, attempt } => (Some(*run), Some(*attempt), None),
            Self::Checks { checks } => (None, None, Some(checks)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Landing {
    pub number: u64,
    pub reviewed_head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci: Option<LandingCi>,
    pub merge_run_id: Option<String>,
    pub merge_commit: Option<String>,
    pub merge_time: Option<DateTime<Utc>>,
    pub since: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LandingQueue {
    #[serde(flatten)]
    pub landing: Landing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_head: Option<String>,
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

impl Step for Landing {
    const FILE: &'static str = "landing.json";
    const GOOD: &'static [&'static str] = &["handed over"];

    fn valid(&self, _: &Common) -> bool {
        self.number > 0
            && commit_id(&self.reviewed_head)
            && self.ci.as_ref().is_none_or(|ci| ci.valid_for(true))
    }
}

impl Step for LandingQueue {
    const FILE: &'static str = "landing-queue.json";
    const GOOD: &'static [&'static str] = &["queued", "merged"];

    fn valid(&self, common: &Common) -> bool {
        self.landing.valid(common)
            && match self.replacement_head.as_deref() {
                Some(head) => {
                    common.state == "ended"
                        && common.reason.as_deref() == Some("head-moved")
                        && head != self.landing.reviewed_head
                        && commit_id(head)
                }
                None => common.state != "ended",
            }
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

/// Identify the daemon that must have fetched a remote writer's receipt.
pub fn writer_owner(writer: &Value) -> io::Result<Option<&str>> {
    Ok(if crate::run::review_signal::is_origin_copy(writer) {
        Some(
            writer["host"]
                .as_str()
                .filter(|host| nonblank(host))
                .ok_or_else(|| io::Error::other("writer run owner is missing"))?,
        )
    } else {
        None
    })
}

/// Read a local receipt or require the named provenance recorded by the daemon.
pub fn read_bound<T: Step>(
    state: &Path,
    run: &str,
    fetched_owner: Option<&str>,
) -> io::Result<Option<Receipt<T>>> {
    read_receipt(state, run, Some(fetched_owner))
}

/// Open the named receipt before decoding its contents and provenance.
fn read_receipt<T: Step>(
    state: &Path,
    run: &str,
    owner: Option<Option<&str>>,
) -> io::Result<Option<Receipt<T>>> {
    let path = directory(state, run)?.join(T::FILE);
    decode_receipt(record_file::open_record(&path), run, owner)
}

/// Parse the same bounded bytes for both the typed receipt and optional provenance check.
fn decode_receipt<T: Step>(
    file: io::Result<fs::File>,
    run: &str,
    owner: Option<Option<&str>>,
) -> io::Result<Option<Receipt<T>>> {
    use std::io::Read;
    let file = match file {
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

/// Publish an entire receipt once. Changes require exactly the next attempt for this run.
pub fn write<T: Step>(state: &Path, receipt: &Receipt<T>) -> io::Result<()> {
    write_receipt(state, receipt, true)
}

/// Save a timed rollback receipt without waiting for a journal notification.
pub fn write_deferred<T: Step>(state: &Path, receipt: &Receipt<T>) -> io::Result<()> {
    write_receipt(state, receipt, false)
}

/// Retry a deferred notification only while a local receipt has a pending marker.
pub fn notify_deferred<T: Step>(state: &Path, run: &str) -> io::Result<()> {
    if notification::<T>(&directory(state, run)?).try_exists()? {
        if let Some(receipt) = read_bound::<T>(state, run, None)? {
            write(state, &receipt)?;
        }
    }
    Ok(())
}

/// Name the receipt's durable notification obligation.
fn notification<T: Step>(directory: &Path) -> PathBuf {
    directory.join(format!("{}.notify-pending", T::FILE))
}

/// Persist the receipt and leave its notification pending when the caller must return promptly.
fn write_receipt<T: Step>(state: &Path, receipt: &Receipt<T>, notify_now: bool) -> io::Result<()> {
    let run = &receipt.common.writer_run_id;
    validate(receipt, run)?;
    let dir = directory(state, run)?;
    record_io::ensure_private_dir(&dir)?;
    let wait = if notify_now {
        Duration::from_secs(3)
    } else {
        Duration::ZERO
    };
    let _lock = crate::lockfile::lock_for(&dir.join("lock"), wait).map_err(io::Error::other)?;
    let pending = notification::<T>(&dir);
    let notify = || {
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
        super::lifecycle::chain_changed(state, run)?;
        fs::remove_file(&pending)
    };
    let attempt = if let Some(previous) = read_bound::<T>(state, run, None)? {
        if &previous == receipt {
            if notify_now && pending.try_exists()? {
                notify()?;
            }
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
    // Keep the notification due across a failed journal write or interrupted publication.
    record_io::atomic_write_private_in_existing_dir(&pending, b"")?;
    #[cfg(unix)]
    fs::File::open(&dir)?.sync_all()?;
    record_io::atomic_write_private_in_existing_dir(&dir.join(T::FILE), &bytes)?;
    if notify_now {
        notify()
    } else {
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
        Ok(())
    }
}

#[path = "chain_record_vote.rs"]
mod vote;
pub use vote::{is_batch_seat, review_vote, trusted_review_vote, Witness};

/// Detect chain evidence using the same directory rule as all receipt readers.
pub fn present(state: &Path, run: &str) -> io::Result<bool> {
    present_in_runs(&state.join("runs"), run)
}

/// Detect chain evidence in the caller's configured runs directory.
pub fn present_in_runs(runs_dir: &Path, run: &str) -> io::Result<bool> {
    if !record::valid_run_id(run) {
        return Err(io::Error::other("invalid run id"));
    }
    match fs::symlink_metadata(runs_dir.join(run).join("chain")) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(io::Error::other("chain path is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[path = "chain_record_transport.rs"]
mod transport;
pub use transport::{import, owned};

#[cfg(test)]
#[path = "chain_record_tests.rs"]
mod tests;
