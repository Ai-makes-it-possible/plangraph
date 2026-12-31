//! Resolve run ownership from acquisition events inside the caller's write transaction.
use super::{events, next_event, Claim, Object, Python, Result, Selection};
use pg_worker_core::run::record::valid_run_id;

pub(in super::super) struct RunBinding {
    run_id: Option<String>,
    epoch: Option<i64>,
}

impl RunBinding {
    pub(in super::super) fn run_at(&self, epoch: i64) -> Option<&str> {
        self.run_id.as_deref().filter(|_| self.epoch == Some(epoch))
    }
}

/// Read the claimant's last actual acquisition, including one preceding a reopen.
pub(in super::super) fn last_claim_binding(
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
        .and_then(|event| {
            event.payload.get("run_id").map(|run| RunBinding {
                run_id: run
                    .as_str()
                    .filter(|id| valid_run_id(id))
                    .map(str::to_owned),
                epoch: event.payload["epoch"].as_i64(),
            })
        });
    Ok(Some(binding))
}
