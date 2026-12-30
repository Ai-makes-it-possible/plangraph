//! Evidence and binding carried from direct ready to the actual local launch.

mod evidence;

use super::{
    card,
    cli::Machine,
    lifecycle::{in_role, launch_spec, session_id, spec_host_is_local, started_at, Host},
    newer::older,
    prompt,
};
use crate::{
    record_file::open_record,
    session::paths::{var, Paths},
};
use evidence::{peer_idle, unattended, Owner};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(in crate::session) const REFUSED_LINE: &str = "fleet-launch: ready refused: ";
pub(super) const PROOF_PREFIX: &str = ".ready-admission-";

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
                .and_then(|card| open_record(&cwd.join(card)).ok())
                .and_then(|file| file.metadata().ok()?.modified().ok());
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
        let checked = |path: &Path, want: &str| {
            let mut bytes = Vec::new();
            let mut file = open_record(path).ok()?;
            file.read_to_end(&mut bytes).ok()?;
            let modified = file.metadata().ok()?.modified().ok()?;
            (format!("{:x}", Sha256::digest(&bytes)) == want).then_some((bytes, modified))
        };
        let pair = checked(&self.handoff, &self.handoff_hash)
            .zip(checked(&self.card, &self.card_hash))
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
            .map_or(card_time, |old| old.min(card_time));
        let save = || -> std::io::Result<_> {
            let dir = tempfile::Builder::new()
                .prefix("ready-")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(state.join("launch"))?;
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

#[derive(Deserialize, Serialize)]
pub(super) struct Binding {
    pub(super) pair: Pair,
    pub(super) guard: Guard,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::session) struct Guard {
    sid: String,
    ready_at: f64,
    admitted: Vec<String>,
    pub(super) receipt: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
pub(in crate::session) struct PeerProof {
    pub(in crate::session) idle: Vec<String>,
    pub(super) live: Vec<String>,
}

pub(super) struct Check<'a> {
    pub(super) host: &'a dyn Host,
    pub(super) state: &'a Path,
    pub(super) config: &'a Path,
    pub(super) attendance: &'a Path,
    pub(super) local: &'a str,
    pub(super) role: &'a str,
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
            admitted: Vec::new(),
            receipt: None,
        })
    }

    /// Recheck all live peers, including previously admitted peers that changed names.
    pub(super) fn check(&mut self, check: &Check<'_>, rows: &[Value]) -> Result<PeerProof, String> {
        let current = launch_spec(check.state, check.role)
            .filter(|spec| spec_host_is_local(spec, check.local))
            .ok_or("ready launch target is no longer local")?;
        let record = current["session_id"].as_str();
        let canonical = check
            .state
            .join("launch")
            .join(format!("{}.json", check.role));
        let committed = Owner::read(&canonical)?;
        let pending = Owner::read(&canonical.with_extension("pending.json"))?;
        let outgoing = rows.iter().find(|r| session_id(r) == self.sid);
        let mut idle = Vec::new();
        for row in rows {
            let peer = session_id(row);
            let is_recorded = committed.matches(row) || pending.matches(row);
            if peer == self.sid
                || !(is_recorded
                    || self.admitted.iter().any(|id| id == peer)
                    || in_role(row, check.role, record))
            {
                continue;
            }
            let live = check.host.ready_live(row).map_err(|error| {
                format!(
                    "live session {peer} of {} could not be ruled out: {error}",
                    check.role
                )
            })?;
            if !live {
                continue;
            }
            let started = started_at(row);
            if is_recorded
                || !outgoing.is_some_and(|own| older(row, own, check.role, record))
                || !(started > 0.0 && started < self.ready_at * 1000.0)
                || !spec_host_is_local(row, check.local)
                || row["status"] != "idle"
                || matches!(row["state"].as_str(), Some("working" | "blocked"))
                || peer_idle(check, row, peer).is_none()
            {
                return Err(format!("live session {peer} of {}", check.role));
            }
            idle.push(peer.to_owned());
        }
        check_leases(check.attendance, check.role, &idle)?;
        self.remember(&idle);
        let mut live = idle.clone();
        if outgoing.is_some_and(|row| check.host.live(row)) {
            live.push(self.sid.clone());
        }
        Ok(PeerProof { idle, live })
    }

    /// Keep the IDs admitted by the child even if they are renamed before a retry.
    pub(super) fn remember(&mut self, peers: &[String]) {
        for id in peers {
            if !self.admitted.contains(id) {
                self.admitted.push(id.clone());
            }
        }
    }

    pub(in crate::session) fn already_live(&self, id: &str, proof: &PeerProof) -> bool {
        id == self.sid
            || self
                .admitted
                .iter()
                .chain(&proof.live)
                .any(|peer| peer == id)
    }

    /// Recheck the local evidence and publish the staged prompt at the command boundary.
    pub(in crate::session) fn admit_local(
        &self,
        paths: &Paths,
        role: &str,
        supplied: &str,
    ) -> Result<PeerProof, String> {
        let restart = prompt::restart_path(&paths.state, role);
        let unwritable = |error: io::Error| format!("restart record unwritable: {error}");
        let staged = prompt::stage(&restart, supplied).map_err(unwritable)?;
        staged.as_file().sync_all().map_err(unwritable)?;
        let host = Machine::new(paths.state.clone(), &paths.home);
        let local = var("FLEET_LOCAL_HOST").unwrap_or_else(crate::session::local_hostname);
        let check = Check {
            host: &host,
            state: &paths.state,
            config: &host.config,
            attendance: &card::attendance_dir(&paths.home),
            local: &local,
            role,
        };
        let rows = host
            .roster()
            .map_err(|e| format!("agents roster unreadable: {e}"))?;
        let proof = self.clone().check(&check, &rows)?;
        let receipt = self
            .receipt
            .as_deref()
            .ok_or("missing ready admission path")?;
        let wire = serde_json::to_string(&proof).map_err(|error| error.to_string())?;
        let saved = prompt::stage(receipt, &wire).map_err(|error| error.to_string())?;
        check_leases(check.attendance, role, &proof.idle)?;
        saved
            .persist(receipt)
            .map_err(|error| error.error.to_string())?;
        if let Err(error) = staged.persist(restart) {
            let _ = fs::remove_file(receipt);
            return Err(unwritable(error.error));
        }
        Ok(proof)
    }
}

fn check_leases(dir: &Path, role: &str, idle: &[String]) -> Result<(), String> {
    for peer in idle {
        if unattended(dir, peer).is_none() {
            return Err(format!(
                "live session {peer} of {role} has unverified attendance"
            ));
        }
    }
    Ok(())
}
