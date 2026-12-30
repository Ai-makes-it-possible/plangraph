//! Evidence and binding carried from direct ready to the actual local launch.

use super::{
    card,
    cli::Machine,
    lifecycle::{in_role, launch_spec, session_id, spec_host_is_local, started_at, Host},
    newer::older,
};
use crate::{
    record_file::open_record,
    session::paths::{var, Paths},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(in crate::session) const PEERS_LINE: &str = "fleet-launch: ready peers ";
pub(in crate::session) const REFUSED_LINE: &str = "fleet-launch: ready refused: ";

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Pair {
    pub(super) handoff: PathBuf,
    pub(super) card: PathBuf,
    handoff_hash: String,
    card_hash: String,
}

impl Pair {
    /// Select two verified snapshots or two verified originals from the same marker.
    pub(super) fn select(marker: &Value, role: &str) -> Result<Self, String> {
        let select = || {
            let cwd = Path::new(marker["cwd"].as_str()?);
            let handoff_hash = marker["handoff_sha256"].as_str()?;
            let card_hash = marker["card_sha256"].as_str()?;
            for (handoff, card) in [("handoff_snapshot", "card_snapshot"), ("handoff", "card")] {
                if let (Some(handoff), Some(card)) =
                    (marker[handoff].as_str(), marker[card].as_str())
                {
                    let pair = Self {
                        handoff: cwd.join(handoff),
                        card: cwd.join(card),
                        handoff_hash: handoff_hash.into(),
                        card_hash: card_hash.into(),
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
    pub(super) fn bytes(&self, role: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
        let checked = |path: &Path, want: &str| {
            let mut bytes = Vec::new();
            open_record(path).ok()?.read_to_end(&mut bytes).ok()?;
            (format!("{:x}", Sha256::digest(&bytes)) == want).then_some(bytes)
        };
        let pair = checked(&self.handoff, &self.handoff_hash)
            .zip(checked(&self.card, &self.card_hash))
            .filter(|(_, bytes)| {
                std::str::from_utf8(bytes)
                    .is_ok_and(|text| card::matches_role(role, &self.card, text))
            });
        pair.ok_or_else(|| "ready pair changed or unreadable".to_owned())
    }

    /// Keep both checked bytes in a private directory unique to this launch.
    pub(super) fn freeze(
        &self,
        state: &Path,
        role: &str,
    ) -> Result<(Self, tempfile::TempDir), String> {
        let (handoff, card) = self.bytes(role)?;
        let save = || -> std::io::Result<_> {
            let dir = tempfile::Builder::new()
                .prefix("ready-")
                .tempdir_in(state.join("launch"))?;
            let mut handoff_path = dir.path().join("handoff.md");
            let card_path = dir
                .path()
                .join(self.card.file_name().ok_or(ErrorKind::InvalidInput)?);
            if handoff_path == card_path {
                handoff_path.set_file_name("ready-handoff.md");
            }
            fs::write(&handoff_path, handoff)?;
            fs::write(&card_path, card)?;
            Ok((
                Self {
                    handoff: handoff_path,
                    card: card_path,
                    handoff_hash: self.handoff_hash.clone(),
                    card_hash: self.card_hash.clone(),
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
        if ready_at <= 0.0 || ready_at > now {
            return Err("invalid ready time".into());
        }
        Ok(Self {
            sid: sid.into(),
            ready_at,
            admitted: Vec::new(),
        })
    }

    /// Recheck all live peers, including previously admitted peers that changed names.
    pub(super) fn check(&mut self, check: &Check<'_>, rows: &[Value]) -> Result<PeerProof, String> {
        let current = launch_spec(check.state, check.role)
            .filter(|spec| spec_host_is_local(spec, check.local))
            .ok_or("ready launch target is no longer local")?;
        let record = current["session_id"].as_str();
        let outgoing = rows.iter().find(|r| session_id(r) == self.sid);
        let mut idle = Vec::new();
        for row in rows {
            let peer = session_id(row);
            if peer == self.sid
                || !(self.admitted.iter().any(|id| id == peer) || in_role(row, check.role, record))
                || !check.host.live(row)
            {
                continue;
            }
            if !outgoing.is_some_and(|own| older(row, own, check.role, record))
                || started_at(row) >= self.ready_at * 1000.0
                || !spec_host_is_local(row, check.local)
                || row["status"] != "idle"
                || matches!(row["state"].as_str(), Some("working" | "blocked"))
                || peer_idle(check.config, check.attendance, row).is_none()
            {
                return Err(format!("live session {peer} of {}", check.role));
            }
            idle.push(peer.to_owned());
        }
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

    /// Read the real local evidence at the child command boundary.
    pub(in crate::session) fn recheck(
        &self,
        paths: &Paths,
        role: &str,
    ) -> Result<PeerProof, String> {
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
        self.clone().check(&check, &rows)
    }
}

/// Distinguish an absent file from unreadable or non-regular evidence.
fn optional_file(path: &Path) -> Option<Option<fs::File>> {
    match open_record(path) {
        Ok(file) => Some(Some(file)),
        Err(err) if err.kind() == ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

/// Read a job's explicit transcript link when the roster row names a job.
fn linked_transcript(config: &Path, row: &Value, sid: &str) -> Option<Option<PathBuf>> {
    let job = row["jobId"]
        .as_str()
        .or_else(|| row["id"].as_str())
        .filter(|id| !id.is_empty())
        // The fleet launch record uses the short session ID when no job ID was captured.
        .unwrap_or(&sid[..8]);
    if job.contains(['/', '\\', '.']) {
        return None;
    }
    let Some(state) = optional_file(&config.join("jobs").join(job).join("state.json"))? else {
        return Some(None);
    };
    let state = serde_json::from_reader::<_, Value>(state).ok()?;
    let Some(path) = state.as_object()?.get("linkScanPath") else {
        return Some(None);
    };
    let path = PathBuf::from(path.as_str()?);
    (path.is_absolute() && path.extension().is_some_and(|ext| ext == "jsonl")).then_some(Some(path))
}

/// Require an unattended session whose project copies and linked transcript are quiet.
fn peer_idle(config: &Path, guard: &Path, row: &Value) -> Option<()> {
    let now = SystemTime::now();
    let id = session_id(row);
    if !crate::session::request::valid_id(id) {
        return None;
    }
    if let Some(file) = optional_file(&guard.join(format!("{id}.attended.json")))? {
        let issued = file
            .metadata()
            .ok()?
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs_f64();
        let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
        let until = serde_json::from_reader::<_, Value>(file).ok()?["until"].as_f64()?;
        if until > now || !(issued..=issued + 3600.0).contains(&until) {
            return None;
        }
    }
    let transcript = format!("{id}.jsonl");
    let quiet_since = now.checked_sub(Duration::from_secs(1800))?;
    let quiet =
        |file: fs::File| (file.metadata().ok()?.modified().ok()? < quiet_since).then_some(());
    let mut found = false;
    if let Some(path) = linked_transcript(config, row, id)? {
        quiet(open_record(&path).ok()?)?;
        found = true;
    }
    match fs::read_dir(config.join("projects")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.ok()?;
                if entry.file_type().ok()?.is_file() {
                    continue;
                }
                if let Some(file) = optional_file(&entry.path().join(&transcript))? {
                    quiet(file)?;
                    found = true;
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    found.then_some(())
}
