//! Durable identities and receipts of the process that owns a resume claim.

use crate::record::Record;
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
    fn valid(self) -> bool {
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

/// Read a single atomically published sidecar, without touching the stable lock inode.
pub fn read_claim_sidecar(
    state_dir: &Path,
    claim: &str,
) -> Result<Option<ClaimSidecar>, LaunchError> {
    if !valid_claim(claim) {
        return Err("invalid-claim");
    }
    let bytes = match fs::read(claim_dir(state_dir).join(format!("{claim}.json"))) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("claim-sidecar-read"),
    };
    let sidecar: ClaimSidecar =
        serde_json::from_slice(&bytes).map_err(|_| "claim-sidecar-invalid")?;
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
