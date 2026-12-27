//! Resolve run ownership from acquisition events inside the caller's write transaction.
use super::{events, next_event, Claim, Object, Python, Result, Selection};

pub(in super::super) struct RunBinding {
    pub run_id: String,
    pub epoch: Option<i64>,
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
    loop {
        match next_event(py, &cursor)? {
            Some(Some(event)) if event.payload["claimed_by"] == holder => {
                return Ok(Some(event.payload["run_id"].as_str().map(|run_id| {
                    RunBinding {
                        run_id: run_id.to_owned(),
                        epoch: event.payload["epoch"].as_i64(),
                    }
                })));
            }
            Some(Some(_)) => {}
            Some(None) => return Ok(Some(None)),
            None => return Ok(None),
        }
    }
}

/// Detect earlier claims by this run on this item inside the new claim transaction.
pub(in super::super) fn previously_claimed(
    py: &Python,
    store: &Object<'_>,
    key: &str,
    run_id: &str,
) -> Result<Option<bool>> {
    let Some(cursor) = events(py, store, key, Selection::ClaimHistory)? else {
        return Ok(None);
    };
    loop {
        match next_event(py, &cursor)? {
            Some(Some(event)) if event.payload["run_id"] == run_id => return Ok(Some(true)),
            Some(Some(_)) => {}
            Some(None) => return Ok(Some(false)),
            None => return Ok(None),
        }
    }
}
