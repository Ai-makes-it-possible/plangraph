//! Resolve run ownership from acquisition events inside the caller's write transaction.
use super::{events, next_event, Claim, Object, Python, Result, Selection};
use pg_worker_core::run::record::valid_run_id;

pub(in super::super) struct RunBinding {
    run_id: Option<Option<String>>,
    epoch: Option<i64>,
}

impl RunBinding {
    pub(in super::super) fn run_at(&self, epoch: i64) -> Option<&str> {
        self.run_id
            .as_ref()?
            .as_deref()
            .filter(|_| self.epoch == Some(epoch))
    }

    pub(in super::super) fn has_run_field(&self) -> bool {
        self.run_id.is_some()
    }

    /// A matching acquisition proves either a readable run or a recorded unbound claim.
    pub(in super::super) fn verifies_epoch(&self, epoch: i64) -> bool {
        epoch > 0 && self.epoch == Some(epoch) && !matches!(self.run_id, Some(None))
    }
}

/// Read the claimant's last actual acquisition, including one preceding a reopen.
pub(in super::super) fn last_claim_binding(
    py: &Python,
    store: &Object<'_>,
    claim: &Claim,
) -> Result<Option<Option<RunBinding>>> {
    Ok(last_acquisition(py, store, claim)?.map(|row| row.filter(RunBinding::has_run_field)))
}

/// Resolve the same acquisition for the show projection, including unbound events.
pub(in super::super) fn last_acquisition(
    py: &Python,
    store: &Object<'_>,
    claim: &Claim,
) -> Result<Option<Option<RunBinding>>> {
    let Some(holder) = claim.claimed_by.as_deref() else {
        return Ok(Some(None));
    };
    let Some(cursor) = events(py, store, &claim.key, Selection::ClaimHistory)? else {
        return Ok(None);
    };
    let Some(event) = next_event(py, &cursor)? else {
        return Ok(None);
    };
    let binding = event
        .filter(|event| event.kind == "claimed" && event.payload["claimed_by"] == holder)
        .map(|event| RunBinding {
            run_id: event.payload.get("run_id").map(|run| {
                run.as_str()
                    .filter(|id| valid_run_id(id))
                    .map(str::to_owned)
            }),
            epoch: event.payload["epoch"].as_i64(),
        });
    Ok(Some(binding))
}
