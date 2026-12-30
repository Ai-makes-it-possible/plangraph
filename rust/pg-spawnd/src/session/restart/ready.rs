//! Evidence and binding carried from direct ready to the actual local launch.

mod admit;
pub(super) mod evidence;
pub(in crate::session) use admit::ready_name_available;

use super::{
    card,
    cli::Machine,
    lifecycle::{
        in_role, launch_spec, session_id, spec_host_is_local, started_at, Host, ReadyProcess,
    },
    newer::older,
};
use crate::record_file::open_record;
use evidence::{peer_idle, Owner, QuietPeer};
use pg_worker_core::run::record_io::private_temp_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(in crate::session) const REFUSED_LINE: &str = "fleet-launch: ready refused: ";
pub(super) const PROOF_PREFIX: &str = ".ready-admission-";
pub(super) const BINDING_PREFIX: &str = ".ready-binding-";
pub(super) const FROZEN_PREFIX: &str = "ready-";

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Pair {
    pub(super) handoff: PathBuf,
    pub(super) card: PathBuf,
    handoff_hash: String,
    card_hash: String,
    #[serde(skip)]
    original_card_time: Option<SystemTime>,
}

impl Pair {
    /// Select two verified snapshots or two verified originals from the same marker.
    pub(super) fn select(marker: &Value, role: &str) -> Result<Self, String> {
        let select = || {
            let cwd = Path::new(marker["cwd"].as_str()?);
            let handoff_hash = marker["handoff_sha256"].as_str()?;
            let card_hash = marker["card_sha256"].as_str()?;
            let original_card_time = marker["card"]
                .as_str()
                .and_then(|card| checked_file(&cwd.join(card), card_hash))
                .map(|(_, modified)| modified);
            for (handoff, card) in [("handoff_snapshot", "card_snapshot"), ("handoff", "card")] {
                if let (Some(handoff), Some(card)) =
                    (marker[handoff].as_str(), marker[card].as_str())
                {
                    let pair = Self {
                        handoff: cwd.join(handoff),
                        card: cwd.join(card),
                        handoff_hash: handoff_hash.into(),
                        card_hash: card_hash.into(),
                        original_card_time,
                    };
                    if pair.bytes(role).is_ok() {
                        return Some(pair);
                    }
                }
            }
            None
        };
        select().ok_or_else(|| "ready pair changed or incomplete".to_owned())
    }

    /// Read and check the bytes as one input, including the card's role.
    pub(super) fn bytes(&self, role: &str) -> Result<(Vec<u8>, Vec<u8>, SystemTime), String> {
        let pair = checked_file(&self.handoff, &self.handoff_hash)
            .zip(checked_file(&self.card, &self.card_hash))
            .filter(|(_, (bytes, _))| {
                std::str::from_utf8(bytes)
                    .is_ok_and(|text| card::matches_role(role, &self.card, text))
            })
            .map(|((handoff, _), (card, modified))| (handoff, card, modified));
        pair.ok_or_else(|| "ready pair changed or unreadable".to_owned())
    }

    /// Keep both checked bytes in a private directory unique to this launch.
    pub(super) fn freeze(
        &self,
        state: &Path,
        role: &str,
    ) -> Result<(Self, tempfile::TempDir), String> {
        let (handoff, card, card_time) = self.bytes(role)?;
        let card_time = self
            .original_card_time
            .map_or(SystemTime::UNIX_EPOCH, |old| old.min(card_time));
        let save = || -> std::io::Result<_> {
            let dir = private_temp_dir(&state.join("launch"), FROZEN_PREFIX, "")?;
            if !crate::session::paths::basename(role) {
                return Err(ErrorKind::InvalidInput.into());
            }
            let handoff_path = dir.path().join(format!("{role}.md"));
            let card_path = handoff_path.with_extension("card.md");
            for (path, bytes) in [(&handoff_path, handoff), (&card_path, card)] {
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)?;
                file.write_all(&bytes)?;
                if path == &card_path {
                    file.set_modified(card_time)?;
                }
            }
            Ok((
                Self {
                    handoff: handoff_path,
                    card: card_path,
                    handoff_hash: self.handoff_hash.clone(),
                    card_hash: self.card_hash.clone(),
                    original_card_time: None,
                },
                dir,
            ))
        };
        save().map_err(|error| format!("ready pair unwritable: {error}"))
    }
}

/// Read the timestamp from the same verified file as its bytes.
fn checked_file(path: &Path, want: &str) -> Option<(Vec<u8>, SystemTime)> {
    let mut bytes = Vec::new();
    let mut file = open_record(path).ok()?;
    file.read_to_end(&mut bytes).ok()?;
    let modified = file.metadata().ok()?.modified().ok()?;
    (format!("{:x}", Sha256::digest(&bytes)) == want).then_some((bytes, modified))
}

#[derive(Deserialize, Serialize)]
pub(super) struct Binding {
    pub(super) pair: Pair,
    pub(super) guard: Guard,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::session) struct Guard {
    sid: String,
    ready_at: f64,
    peers: BTreeMap<String, ReadyProcess>,
    observed: BTreeSet<String>,
    pub(super) receipt: Option<PathBuf>,
    pub(super) prompt_source: Option<PathBuf>,
}

#[derive(Default, Deserialize, Serialize)]
pub(in crate::session) struct PeerProof {
    pub(in crate::session) idle: Vec<String>,
    pub(super) live: Vec<String>,
    pub(in crate::session) sessions: BTreeSet<String>,
    peers: BTreeMap<String, ReadyProcess>,
    pub(super) acknowledged: bool,
    pub(super) may_have_started: bool,
    pub(super) failed_without_ack: bool,
    #[serde(skip)]
    pub(in crate::session) diagnostic_floor_ms: Option<u128>,
}

pub(super) struct Check<'a> {
    pub(super) host: &'a dyn Host,
    pub(super) state: &'a Path,
    pub(super) config: &'a Path,
    pub(super) attendance: &'a Path,
    pub(super) local: &'a str,
    pub(super) role: &'a str,
}

struct Owners {
    selected: Option<String>,
    records: [Owner; 2],
}

impl Check<'_> {
    fn owners(&self) -> Result<Owners, String> {
        let current = launch_spec(self.state, self.role)
            .filter(|spec| spec_host_is_local(spec, self.local))
            .ok_or("ready launch target is no longer local")?;
        let canonical = self
            .state
            .join("launch")
            .join(format!("{}.json", self.role));
        Ok(Owners {
            selected: current["session_id"].as_str().map(str::to_owned),
            records: [
                Owner::read(&canonical)?,
                Owner::read(&canonical.with_extension("pending.json"))?,
            ],
        })
    }

    fn live(&self, row: &Value) -> Result<Option<ReadyProcess>, String> {
        self.host.ready_process(row).map_err(|error| {
            format!(
                "live session {} of {} could not be ruled out: {error}",
                session_id(row),
                self.role
            )
        })
    }
}

impl Guard {
    /// Bind peer age and eligibility to this ready event.
    pub(super) fn new(sid: &str, ready_at: f64, now: f64) -> Result<Self, String> {
        if !ready_at.is_finite() || ready_at <= 0.0 || ready_at > now {
            return Err("invalid ready time".into());
        }
        Ok(Self {
            sid: sid.into(),
            ready_at,
            peers: BTreeMap::new(),
            observed: BTreeSet::new(),
            receipt: None,
            prompt_source: None,
        })
    }

    /// Recheck all live peers, including previously admitted peers that changed names.
    pub(super) fn check(&mut self, check: &Check<'_>, rows: &[Value]) -> Result<PeerProof, String> {
        let owners = check.owners()?;
        self.check_missing(check.role, rows)?;
        let outgoing = rows.iter().find(|r| session_id(r) == self.sid);
        let mut activity = Vec::new();
        for row in rows {
            let peer = session_id(row);
            let is_recorded = owners.records.iter().any(|owner| owner.matches(row));
            if peer == self.sid
                || !(is_recorded
                    || self.peers.contains_key(peer)
                    || in_role(row, check.role, owners.selected.as_deref()))
            {
                continue;
            }
            let Some(process) = self.check_process(check, row)? else {
                continue;
            };
            let started = started_at(row);
            if is_recorded
                || !outgoing
                    .is_some_and(|own| older(row, own, check.role, owners.selected.as_deref()))
                || !(started > 0.0 && started < self.ready_at * 1000.0)
                || !spec_host_is_local(row, check.local)
                || row["status"] != "idle"
                || matches!(row["state"].as_str(), Some("working" | "blocked"))
            {
                return Err(format!("live session {peer} of {}", check.role));
            }
            activity.push(
                peer_idle(check, row, peer, process)
                    .ok_or_else(|| format!("live session {peer} of {}", check.role))?,
            );
        }
        revalidate(check, &activity)?;
        let idle: Vec<_> = activity.iter().map(|peer| peer.id.clone()).collect();
        self.peers.extend(
            activity
                .iter()
                .map(|peer| (peer.id.clone(), peer.process.clone())),
        );
        let mut live = idle.clone();
        if outgoing.is_some_and(|row| check.host.live(row)) {
            live.push(self.sid.clone());
        }
        observe(&mut self.observed, rows);
        Ok(PeerProof {
            idle,
            live,
            sessions: self.observed.clone(),
            peers: self.peers.clone(),
            acknowledged: false,
            may_have_started: false,
            failed_without_ack: false,
            diagnostic_floor_ms: None,
        })
    }

    /// A row can lose its daemon mapping and resolve to a different, still-live process.
    fn check_process(
        &self,
        check: &Check<'_>,
        row: &Value,
    ) -> Result<Option<ReadyProcess>, String> {
        let current = check.live(row)?;
        let peer = session_id(row);
        if self
            .peers
            .get(peer)
            .is_some_and(|old| Some(old) != current.as_ref())
        {
            self.check_exited(check.role, peer)?;
        }
        Ok(current)
    }

    /// An omitted row proves nothing about a process previously seen alive.
    fn check_missing(&self, role: &str, rows: &[Value]) -> Result<(), String> {
        for peer in self.peers.keys() {
            if !rows.iter().any(|row| session_id(row) == peer) {
                self.check_exited(role, peer)?;
            }
        }
        Ok(())
    }

    /// A previously verified PID may disappear or be reused by a different process.
    fn check_exited(&self, role: &str, peer: &str) -> Result<(), String> {
        if let Some(process) = self.peers.get(peer) {
            if !matches!(process.still_running(), Ok(false)) {
                return Err(format!(
                    "live session {peer} of {role} has no verified exit during admission"
                ));
            }
        }
        Ok(())
    }

    /// Carry every child observation into the next parent admission and launch.
    pub(super) fn inherit(&mut self, proof: &PeerProof) {
        self.peers.extend(proof.peers.clone());
        self.observed.extend(proof.sessions.iter().cloned());
    }

    /// Persist the ready predecessor and a durable prompt source when a verified copy supplied it.
    pub(in crate::session) fn record(&self, spec: &mut Value) {
        spec["predecessor_session_id"] = Value::String(self.sid.clone());
        if let Some(path) = &self.prompt_source {
            spec["prompt_file"] = serde_json::json!(path);
        }
    }

    pub(in crate::session) fn already_live(&self, id: &str, proof: &PeerProof) -> bool {
        id.eq_ignore_ascii_case(&self.sid) || proof.sessions.contains(&id.to_ascii_lowercase())
    }
}

/// Track identities separately from the role's live-peer baseline.
pub(super) fn observe(seen: &mut BTreeSet<String>, rows: &[Value]) {
    seen.extend(
        rows.iter()
            .map(session_id)
            .filter(|id| !id.is_empty())
            .map(str::to_ascii_lowercase),
    );
}

/// Look up the daemon job published for the particular child being retried.
pub(super) fn pending_job(state: &Path, role: &str, id: &str) -> Option<String> {
    let pending = state.join("launch").join(format!("{role}.pending.json"));
    let record = crate::record_file::read_json(&pending).ok()?;
    if record["session_id"] != id {
        return None;
    }
    record["job_id"].as_str().map(str::to_owned)
}

fn revalidate(check: &Check<'_>, activity: &[QuietPeer]) -> Result<(), String> {
    for peer in activity {
        if !peer.still_quiet(check.attendance) {
            return Err(format!(
                "live session {} of {} changed during admission",
                peer.id, check.role
            ));
        }
    }
    Ok(())
}
