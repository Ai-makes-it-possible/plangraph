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
const COMPACT_VOTE_BYTES: u64 = 4 * 1024;

#[path = "chain_record_vote.rs"]
mod vote;
pub use vote::{refuse_waiting, refuse_waiting_before, ReaderFamily, VoteSummary};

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

    /// A digest replaces the explicit item roster in a compact vote.
    fn items_digest(&self) -> Option<&str> {
        None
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
    /// The acquiring run must be sent on lease writes for these grants.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run_bound: bool,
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
            && (!self.run_bound
                || self
                    .launch_claimed
                    .as_ref()
                    .is_some_and(|keys| keys.len() == self.epochs.len()))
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<VoteSummary>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Seat {
    pub computer: String,
    pub run_id: String,
    pub served_family: String,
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
    let items = if receipt.detail.items_digest().is_some() {
        row.items.is_empty()
    } else {
        !row.items.is_empty()
            && row.items.iter().all(|item| {
                record::valid_item_key(&item.key)
                    && nonblank(&item.revision)
                    && unique.insert(&item.key)
            })
    };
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

/// Bind both forms of a vote to the same ordered roster on replacement.
fn same_items<T: Step>(left: &Receipt<T>, right: &Receipt<T>) -> bool {
    match (left.detail.items_digest(), right.detail.items_digest()) {
        (None, None) => left.common.items == right.common.items,
        (Some(a), Some(b)) => a == b,
        (Some(digest), None) => digest == VoteSummary::items_digest(&right.common.items),
        (None, Some(digest)) => digest == VoteSummary::items_digest(&left.common.items),
    }
}

/// Compact votes have their own limit within the unchanged chain budget.
fn size_limit(detail: &impl Step) -> u64 {
    detail
        .items_digest()
        .map_or(MAX_BYTES, |_| COMPACT_VOTE_BYTES)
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
    use std::io::Read;
    let path = directory(state, run)?.join(T::FILE);
    let file = match record_file::open_record(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    let row: Receipt<T> = (bytes.len() as u64 <= MAX_BYTES)
        .then(|| serde_json::from_slice(&bytes))
        .ok_or_else(|| io::Error::other("chain record exceeds size limit"))??;
    if bytes.len() as u64 > size_limit(&row.detail) {
        let mut wire: BTreeMap<String, Value> = serde_json::from_slice(&bytes)?;
        let provenance = wire.remove("fetched_from");
        if !provenance
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(nonblank)
            || serde_json::to_vec(&wire)?.len() as u64 > size_limit(&row.detail)
        {
            return Err(io::Error::other("chain record exceeds size limit"));
        }
    }
    validate(&row, run)?;
    Ok(Some(row))
}

/// Publish an entire receipt once. Changes require exactly the next attempt for this run.
pub fn write<T: Step>(state: &Path, receipt: &Receipt<T>) -> io::Result<()> {
    write_receipt(state, receipt, true, None, &|| Ok(()))
}

/// [`write`] whose waits for the run folder and the journal end at the monotonic `cutoff`.
pub fn write_before<T: Step>(
    state: &Path,
    receipt: &Receipt<T>,
    cutoff: std::time::Instant,
) -> io::Result<()> {
    write_receipt(state, receipt, true, Some(cutoff), &|| Ok(()))
}

/// Publish a vote whose live basis must still match just before its atomic rename.
pub fn write_vote_checked(
    state: &Path,
    receipt: &Receipt<Vote>,
    check: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    write_receipt(state, receipt, true, None, &check)
}

/// Save a timed rollback receipt without waiting for a journal notification.
pub fn write_deferred<T: Step>(state: &Path, receipt: &Receipt<T>) -> io::Result<()> {
    write_receipt(state, receipt, false, None, &|| Ok(()))
}

/// Persist the receipt and leave its notification pending when the caller must return promptly.
fn write_receipt<T: Step>(
    state: &Path,
    receipt: &Receipt<T>,
    notify_now: bool,
    cutoff: Option<std::time::Instant>,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let run = &receipt.common.writer_run_id;
    validate(receipt, run)?;
    let dir = directory(state, run)?;
    record_io::ensure_private_dir(&dir)?;
    let wait = if notify_now {
        cutoff.map_or(Duration::from_secs(3), |end| {
            Duration::from_secs(3).min(end.saturating_duration_since(std::time::Instant::now()))
        })
    } else {
        Duration::ZERO
    };
    let _lock = crate::lockfile::lock_for(&dir.join("lock"), wait).map_err(io::Error::other)?;
    check()?;
    let pending = dir.join(format!("{}.notify-pending", T::FILE));
    let compact = receipt.detail.items_digest().is_some();
    let sync = || -> io::Result<()> {
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
        Ok(())
    };
    let notify = || {
        sync()?;
        super::lifecycle::chain_changed_after(state, run, cutoff, || Ok(()))?;
        fs::remove_file(&pending)
    };
    let publish_vote = |commit: &dyn Fn() -> io::Result<()>| {
        super::lifecycle::chain_changed_after(state, run, cutoff, || {
            commit().and_then(|()| sync())
        })?;
        fs::remove_file(&pending)
    };
    let attempt = if let Some(previous) = read::<T>(state, run)? {
        if &previous == receipt {
            if notify_now && pending.try_exists()? {
                if compact {
                    publish_vote(check)?;
                } else {
                    notify()?;
                }
            } else if compact {
                check()?;
            }
            return Ok(());
        }
        if previous.common.batch_id != receipt.common.batch_id
            || previous.common.repository != receipt.common.repository
            || !same_items(&previous, receipt)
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
    if bytes.len() as u64 > size_limit(&receipt.detail) {
        return Err(io::Error::other("chain record exceeds size limit"));
    }
    // Keep the notification due across a failed journal write or interrupted publication.
    record_io::atomic_write_private_in_existing_dir(&pending, b"")?;
    sync()?;
    if notify_now && compact {
        return publish_vote(&|| {
            record_io::atomic_write_private_checked(&dir.join(T::FILE), &bytes, check)
        });
    }
    record_io::atomic_write_private_in_existing_dir(&dir.join(T::FILE), &bytes)?;
    if notify_now {
        notify()
    } else {
        sync()
    }
}

#[path = "chain_record_publication.rs"]
mod publication;
pub use publication::{write_install_checked, Activation, GoalAnswer, Install};

#[path = "chain_record_transport.rs"]
mod transport;
pub use transport::{import, owned};

#[cfg(test)]
#[path = "chain_record_tests.rs"]
mod tests;
