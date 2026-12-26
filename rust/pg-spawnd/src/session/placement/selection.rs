use super::Host;
use pg_worker_core::admission::{self, live, Capabilities};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The origin's chosen registry ID and host-bound readiness accompany a forwarded session.
#[derive(Clone, Deserialize, Serialize)]
pub(in crate::session) struct ForwardedPlacement {
    pub host: String,
    pub run_id: Option<String>,
    pub readiness: Capabilities,
}

pub(in crate::session) struct Selected {
    pub host: Host,
    pub(super) state: PathBuf,
    pub(super) request: admission::Request,
    pub evidence: ForwardedPlacement,
    pub(super) forwarded: bool,
}

impl Selected {
    /// Re-evaluate the pinned selection under the ledger lock after launch preflight.
    pub fn admit(self) -> Result<Option<Reservation>, String> {
        let Some(id) = self.evidence.run_id.filter(|_| !self.forwarded) else {
            return Ok(None);
        };
        let choice = live::commit(&self.state, self.request, &id, None)
            .map_err(|error| format!("placement_unavailable: {error}"))?;
        if choice.host.is_none() {
            return Err(choice
                .refusals
                .first()
                .map_or(choice.reason, |row| row.reason.clone()));
        }
        Ok(Some(Reservation {
            state: self.state,
            id,
            retain: false,
        }))
    }
}

pub(in crate::session) struct Reservation {
    state: PathBuf,
    id: String,
    retain: bool,
}

impl Reservation {
    /// Leave the promise in place after a start, including an uncertain remote acknowledgement.
    pub fn started(&mut self) {
        self.retain = true;
    }

    /// Release the promise once a partial start has been confirmed stopped.
    pub fn stopped(&mut self) {
        self.retain = false;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.retain {
            if let Err(error) = admission::ledger::release(&self.state, &self.id) {
                eprintln!(
                    "fleet-launch: cannot release placement {}: {error}",
                    self.id
                );
            }
        }
    }
}
