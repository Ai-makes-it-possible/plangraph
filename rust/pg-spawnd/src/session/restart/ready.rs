//! Evidence and binding carried from direct ready to the actual local launch.

mod admit;
pub(super) mod digest;
pub(super) mod evidence;
mod pair;
mod process;
mod replacement;
mod witness;
pub(in crate::session) use admit::ready_name_available;
pub(super) use pair::Pair;

use super::{
    card,
    cli::Machine,
    lifecycle::{
        in_role, launch_spec, session_id, spec_host_is_local, started_at, Host, ReadyProcess,
    },
    newer::older,
};
use evidence::{peer_idle, revalidate, Owner};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(in crate::session) const REFUSED_LINE: &str = "fleet-launch: ready refused: ";
pub(super) const PROOF_PREFIX: &str = ".ready-admission-";
pub(super) const BINDING_PREFIX: &str = ".ready-binding-";
pub(super) const FROZEN_PREFIX: &str = "ready-";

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
            if current
                .as_ref()
                .is_some_and(|process| !replacement::qualifies(process, row, self.ready_at))
            {
                return Err(format!(
                    "live session {peer} of {} lacks eligibility evidence for its replacement process",
                    check.role
                ));
            }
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
    pub(in crate::session) fn record(&self, spec: &mut Value, launched_ms: u128) {
        spec["predecessor_session_id"] = Value::String(self.sid.clone());
        spec["predecessor_card"] = spec["card"].clone();
        spec["ready_launched_ms"] = serde_json::json!(launched_ms);
        if let Some(path) = &self.prompt_source {
            spec["prompt_file"] = serde_json::json!(path);
        }
    }

    pub(in crate::session) fn already_live(&self, id: &str, proof: &PeerProof) -> bool {
        id.eq_ignore_ascii_case(&self.sid) || proof.sessions.contains(&id.to_ascii_lowercase())
    }

    pub(in crate::session) fn predecessor(&self) -> &str {
        &self.sid
    }
}

/// Retain the ready pair for the same session even when its resume selects another card.
pub(in crate::session) fn retain_predecessor(
    previous: &Value,
    spec: &mut Value,
    same_session: bool,
) {
    if !same_session {
        let fields = spec.as_object_mut().expect("launch spec object");
        fields.remove("predecessor_session_id");
        fields.remove("predecessor_card");
        fields.remove("ready_launched_ms");
    } else if previous["predecessor_session_id"].is_string()
        && previous.get("predecessor_card").is_none()
    {
        spec["predecessor_card"] = previous["card"].as_str().map_or_else(
            || {
                serde_json::json!(previous["handoff"]
                    .as_str()
                    .map(|path| Path::new(path).with_extension("card.md")))
            },
            |path| serde_json::json!(path),
        );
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
