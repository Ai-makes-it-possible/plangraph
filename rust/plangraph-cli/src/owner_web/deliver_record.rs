//! Local delivery history and the handoff between pass folders.
use super::{Config, Folder, KEEPER_LIMIT};
use crate::atomic;
use crate::pass::folder;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

pub(super) const RECORD: &str = "owner-web.sent.json";

/// The eligibility cutoff and delivery progress of the current pass folder.
#[derive(Serialize, Deserialize, PartialEq)]
pub(super) struct Record {
    pub since: DateTime<Utc>,
    pub sent: BTreeMap<String, Sent>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending: BTreeMap<String, Route>,
}

/// A notice already appended. The line number belongs to its origin folder.
#[derive(Serialize, Deserialize, PartialEq)]
pub(super) struct Sent {
    pub seq: i64,
    pub to: Option<String>,
    pub line: usize,
    pub at: DateTime<Utc>,
    pub told: bool,
    pub taken: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Route>,
}

impl Sent {
    /// A fallback can be followed until there is evidence it reached a session.
    pub(super) fn needs_fallback_receipt(&self) -> bool {
        self.to.is_none() && self.taken.is_none()
    }

    /// Older services marked fallbacks told without saving the recipient or its receipt.
    pub(super) fn unverified_legacy_fallback(&self) -> bool {
        self.fallback.is_none() && self.needs_fallback_receipt()
    }
}

/// A destination reserved before an append, with the evidence needed for retries.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Route {
    pub seq: i64,
    pub role: String,
    pub reason: Option<String>,
    pub urgent: bool,
    pub folder: PathBuf,
    pub seen_before: Option<folder::SeenVersion>,
}

/// Find the previous ledger after a settings change. Older anchors contain just a time.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
enum Anchor {
    Folder { since: DateTime<Utc>, path: PathBuf },
    Cutoff(DateTime<Utc>),
}

pub(in crate::owner_web) struct History {
    anchor: PathBuf,
    legacy: PathBuf,
    explicit: bool,
}

impl History {
    /// The explicit legacy folder can identify a previously configured custom path.
    pub fn new(config: &Config) -> Self {
        Self {
            anchor: config.notice_cutoff.clone(),
            legacy: config
                .previous_pass_dir
                .clone()
                .unwrap_or_else(|| config.default_pass_dir.clone()),
            explicit: config.previous_pass_dir.is_some(),
        }
    }

    /// Place the test anchor and legacy ledger inside the same fixture.
    #[cfg(test)]
    pub fn fixture(anchor: PathBuf, folder: &Folder) -> Self {
        Self {
            anchor,
            legacy: folder.0.clone(),
            explicit: false,
        }
    }

    /// Serialise folder switches where the shared state directory is available.
    pub fn lock(&self) -> io::Result<File> {
        let parent = self.anchor.parent().ok_or(io::ErrorKind::InvalidInput)?;
        pg_worker_core::run::record_io::ensure_private_dir(parent)?;
        atomic::lock_for(&self.anchor, KEEPER_LIMIT)
    }

    /// A destination ledger can be used even when the independent anchor cannot be written.
    pub fn ready(&self, folder: &Folder) -> bool {
        folder::can_replace(&folder.0.join(RECORD))
            && self
                .load(folder, Utc::now(), folder::can_replace(&self.anchor))
                .is_ok()
    }

    /// Reconcile the destination ledger with its predecessor before delivering anything.
    pub(super) fn load(
        &self,
        folder: &Folder,
        now: DateTime<Utc>,
        anchor_writable: bool,
    ) -> io::Result<Record> {
        let mut record = read_record(&folder.0)?;
        let anchor = read_local::<Anchor>(&self.anchor);
        let previous = match &anchor {
            Ok(Some(Anchor::Folder { path, .. })) => path,
            _ => &self.legacy,
        };
        let migrating = previous != &folder.0;
        let had_previous = matches!(&anchor, Ok(Some(Anchor::Folder { .. }))) || self.explicit;
        if migrating {
            let previous_record = match read_record(previous) {
                Err(error)
                    if !had_previous
                        && (error.kind() == io::ErrorKind::NotADirectory
                            || (record.is_some()
                                && error.kind() == io::ErrorKind::PermissionDenied)) =>
                {
                    None
                }
                result => result?,
            };
            match previous_record {
                Some(prior) => {
                    let prior = with_origin(prior, previous);
                    record = Some(match record {
                        Some(current) => merge(current, prior),
                        None => prior,
                    });
                }
                None if had_previous => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "previous notice ledger is missing",
                    ));
                }
                None => {}
            }
        }
        let cutoff = match anchor {
            Ok(Some(Anchor::Folder { since, .. } | Anchor::Cutoff(since))) => Some(since),
            Err(error) if record.is_none() => return Err(error),
            _ => None,
        };
        if record.is_none() && cutoff.is_none() && !anchor_writable {
            return Err(io::Error::other("cannot initialise the notice cutoff"));
        }
        let mut record = record.unwrap_or_else(|| Record {
            since: cutoff.unwrap_or(now),
            sent: BTreeMap::new(),
            pending: BTreeMap::new(),
        });
        if let Some(cutoff) = cutoff {
            record.since = record.since.min(cutoff);
        }
        Ok(record)
    }

    /// Publish the new location only after its merged ledger is on disk.
    pub fn remember(&self, folder: &Folder, since: DateTime<Utc>) -> io::Result<()> {
        let anchor = Anchor::Folder {
            since,
            path: folder.0.clone(),
        };
        if read_local::<Anchor>(&self.anchor).ok().flatten().as_ref() != Some(&anchor) {
            write_local(&self.anchor, &anchor)?;
        }
        Ok(())
    }

    /// Record the first start even if it has no writable folder to point to yet.
    pub fn remember_cutoff(&self, folder: &Folder, now: DateTime<Utc>) -> io::Result<()> {
        if read_local::<Anchor>(&self.anchor)?.is_none() {
            let since = self
                .load(folder, now, true)
                .map_or(now, |record| record.since);
            write_local(&self.anchor, &Anchor::Cutoff(since))?;
        }
        Ok(())
    }
}

/// Keep references to old event line numbers bound to the source folder.
fn with_origin(mut record: Record, folder: &Path) -> Record {
    for sent in record.sent.values_mut() {
        if sent.origin.is_none() {
            sent.origin = Some(folder.to_owned());
        }
    }
    record
}

/// Merge on the newest sequence and keep the furthest progress for the same sequence.
fn merge(mut current: Record, prior: Record) -> Record {
    current.since = current.since.min(prior.since);
    for (key, prior) in prior.sent {
        match current.sent.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(prior);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let current = entry.get_mut();
                if current.seq < prior.seq
                    || (current.seq == prior.seq && current.unverified_legacy_fallback())
                {
                    *current = prior;
                } else if current.seq == prior.seq && !prior.unverified_legacy_fallback() {
                    let told = current.told || prior.told;
                    let taken = current.taken.into_iter().chain(prior.taken).min();
                    let rank = |s: &Sent| (s.taken.is_some(), s.told);
                    if rank(current) < rank(&prior) {
                        *current = prior;
                    }
                    current.told = told;
                    current.taken = taken;
                }
            }
        }
    }
    for (key, route) in prior.pending {
        if current
            .pending
            .get(&key)
            .is_none_or(|existing| existing.seq <= route.seq)
        {
            current.pending.insert(key, route);
        }
    }
    current.pending.retain(|key, route| {
        current.sent.get(key).is_none_or(|sent| {
            sent.seq < route.seq || (sent.seq == route.seq && sent.needs_fallback_receipt())
        })
    });
    current
}

/// Read a complete ledger snapshot from the given pass folder.
pub(super) fn read_record(folder: &Path) -> io::Result<Option<Record>> {
    read_local(&folder.join(RECORD))
}

/// Read local state, treating an absent regular file as uninitialised state.
fn read_local<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match folder::read(path) {
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Replace the state atomically while its caller holds the relevant lock.
pub(super) fn write_local<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    atomic::write(path, &serde_json::to_vec(value)?)
}
