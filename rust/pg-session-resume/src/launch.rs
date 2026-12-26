//! Durable identities and receipts of the process that owns a resume claim.

use crate::lock::{Lock, LockError};
use crate::record::{open_regular, Record};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
mod wrapper;
#[cfg(target_os = "linux")]
pub use wrapper::launch;

pub type LaunchError = &'static str;

/// The claim saved by the tick before spawning the wrapper.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Claim {
    pub id: String,
    pub lane: String,
    pub round: u64,
    pub head: String,
    pub cwd: PathBuf,
    pub offset: u64,
}

/// A Linux process number bound to field 22 of its stat record.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Identity {
    pub pid: u32,
    pub start: u64,
}

impl Identity {
    /// A usable process identity never names init or an unknown start time.
    pub(crate) fn valid(self) -> bool {
        self.pid > 1 && self.start > 0
    }
}

/// The live process evidence for an identity named by the sidecar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimProcess {
    Matches,
    Gone,
    Unknown,
    Reused,
    Mismatch,
}

/// The agent child's final exit status, kept with its launch identity.
#[derive(Debug, Deserialize, Serialize)]
pub struct ChildExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

/// Evidence written only by the wrapper that holds the stable claim lock.
#[derive(Debug, Deserialize, Serialize)]
pub struct ClaimSidecar {
    pub claim: String,
    pub lane: String,
    pub round: u64,
    pub head: String,
    pub cwd: PathBuf,
    pub offset: u64,
    pub wrapper: Identity,
    pub child: Option<Identity>,
    pub spawned: bool,
    /// False before dispatch, true once exec may have happened, absent in older sidecars.
    pub exec_pending: Option<bool>,
    pub launched_at: Option<u64>,
    pub launched_ns: Option<u64>,
    pub exit: Option<ChildExit>,
    pub failure: Option<String>,
    pub prompt: Option<String>,
}

impl ClaimSidecar {
    /// Require the full claim binding before accepting wrapper evidence.
    pub fn matches(&self, claim: &Claim) -> bool {
        self.claim == claim.id
            && self.lane == claim.lane
            && self.round == claim.round
            && self.head == claim.head
            && self.cwd == claim.cwd
            && self.offset == claim.offset
    }

    /// An incomplete or contradictory publication supplies no launch evidence.
    fn valid(&self) -> bool {
        self.wrapper.valid()
            && if self.spawned {
                self.child.is_some_and(Identity::valid)
                    && self.exec_pending != Some(false)
                    && self.launched_at.is_some_and(|ts| ts > 0)
                    && self
                        .launched_ns
                        .is_some_and(|ns| Some(ns / 1_000_000_000) == self.launched_at)
                    && self.prompt.is_some()
                    && self.failure.is_none()
            } else {
                self.child.is_none()
                    && self.launched_at.is_none()
                    && self.launched_ns.is_none()
                    && self.exit.is_none()
            }
    }
}

/// Reject path syntax in identifiers before resolving the lock or sidecar.
pub fn valid_claim(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Recover the claim from the canonical record.
pub fn record_claim(rec: &Record) -> Option<Claim> {
    serde_json::from_value(rec.resume()?.get("claim")?.clone()).ok()
}

/// The wrapper's files live beside the record directory.
fn claim_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("launch/resume-claims")
}

/// Take the same stable lock for exec and for recovery of an interrupted owner.
pub(crate) fn claim_lock(state: &Path, id: &str) -> Result<Lock, LaunchError> {
    if !valid_claim(id) {
        return Err("invalid-claim");
    }
    let dir = claim_dir(state);
    fs::create_dir_all(&dir)
        .and_then(|()| fs::File::open(state.join("launch"))?.sync_all())
        .map_err(|_| "claim-directory-io")?;
    Lock::try_acquire(&dir.join(format!("{id}.lock"))).map_err(|error| match error {
        LockError::Busy => "claim-lock-busy",
        LockError::Io => "claim-lock-io",
    })
}

/// Read a single atomically published sidecar, without touching the stable lock inode.
pub fn read_claim_sidecar(
    state_dir: &Path,
    claim: &str,
) -> Result<Option<ClaimSidecar>, LaunchError> {
    if !valid_claim(claim) {
        return Err("invalid-claim");
    }
    let path = claim_dir(state_dir).join(format!("{claim}.json"));
    let file = match open_regular(&path) {
        Ok(file) => file,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && path
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(_) => return Err("claim-sidecar-read"),
    };
    let sidecar: ClaimSidecar =
        serde_json::from_reader(io::BufReader::new(file)).map_err(|error| {
            if error.is_io() {
                "claim-sidecar-read"
            } else {
                "claim-sidecar-invalid"
            }
        })?;
    if sidecar.claim != claim || !sidecar.valid() {
        return Err("claim-sidecar-invalid");
    }
    Ok(Some(sidecar))
}

/// Without procfs there is no way to bind the wrapper and child to their start times.
#[cfg(not(target_os = "linux"))]
pub fn launch(_state_dir: &Path, _pr_dir: &Path, _claim: &str) -> Result<(), LaunchError> {
    Err("launch-requires-linux")
}
