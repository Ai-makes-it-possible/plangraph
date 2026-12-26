//! Claim, compensate and release the roster of one writer batch.
use super::*;

/// Claim every member of `batch` in order, then keep the claims that hold their files against
/// every other claimed item. Only claims this host holds count as its own batch: a member
/// another host holds is a rival like any other item. A refused claim or a yielded reservation
/// excludes that item from future picks and releases this batch before recomputing it.
/// Infrastructure failures release every claim of this batch. The items dropped on the way,
/// with their reasons, go to `dropped` even when the batch fails.
pub(super) fn claim_batch(
    batch: &[Task],
    launch: &mut impl Launch,
    dropped: &mut Vec<Value>,
) -> Result<Vec<(Task, u64)>, Value> {
    let mut claimed: Vec<(Task, u64)> = Vec::new();
    for item in batch {
        // The switch and the limits are read again before each claim.
        if let Some((reason, fault)) = launch.start_hold() {
            let failures = release_held(&claimed, launch, dropped);
            let error = fault || !failures.is_empty();
            return Err(stopped(with_failures(reason, &failures), error));
        }
        match launch.claim(&item.key) {
            Ok(epoch) => claimed.push((item.clone(), epoch)),
            Err(ClaimError::Refused(reason)) => {
                dropped.push(json!({"item_key":item.key,"reason":reason}));
                // The highest-priority item is out: the caller picks again from the rest.
                if claimed.is_empty() && item.key == batch[0].key {
                    return Ok(Vec::new());
                }
            }
            Err(e) => {
                let failures = release_held(&claimed, launch, dropped);
                return Err(failed(with_failures(e.to_string(), &failures)));
            }
        }
    }
    // Claims this host still holds or has not checked yet: a member that yielded is released
    // and no longer a batch mate for the checks after it.
    let mut own: Vec<String> = claimed.iter().map(|(t, _)| t.key.clone()).collect();
    let mut held: Vec<(Task, u64)> = Vec::new();
    for (at, (item, epoch)) in claimed.iter().enumerate() {
        match launch.rival(&item.key, &item.files, &own) {
            Ok(None) => held.push((item.clone(), *epoch)),
            Ok(Some(rival)) => {
                let reason = match launch.release_pending(&item.key, *epoch, own.len() as u32) {
                    Ok(()) => format!("files_reserved_by:{rival}"),
                    Err(e) => format!("files_reserved_by:{rival}; release failed: {e}; claim left to keeper lease"),
                };
                own.retain(|key| *key != item.key);
                dropped.push(json!({"item_key":item.key,"reason":reason}));
            }
            Err(e) => {
                // Release what is still claimed: the held members and this one with the
                // unchecked rest. A yielded member was released already.
                let mut pending = held.clone();
                pending.extend(claimed[at..].iter().cloned());
                let failures = release_held(&pending, launch, dropped);
                return Err(failed(with_failures(
                    format!("reservation check failed: {e}"),
                    &failures,
                )));
            }
        }
    }
    // A dropped member may have been the only link between two other members. Start a fresh
    // selection from the next ready inventory so every launched batch is connected.
    if held.len() != batch.len() {
        release_held(&held, launch, dropped);
        return Ok(Vec::new());
    }
    Ok(held)
}
/// Release each claim by its own epoch; the failures, as (key, error), stay held until expiry.
pub(super) fn release_held(
    held: &[(Task, u64)],
    launch: &mut impl Launch,
    skipped: &mut Vec<Value>,
) -> Vec<(String, String)> {
    held.iter()
        .enumerate()
        .filter_map(|(at, (item, epoch))| {
            launch
                .release_pending(&item.key, *epoch, (held.len() - at) as u32)
                .err()
                .map(|e| {
                    skipped
                        .push(json!({"item_key":item.key,"reason":format!("release failed: {e}; claim left to keeper lease")}));
                    (item.key.clone(), e)
                })
        })
        .collect()
}
pub(super) fn with_failures(reason: String, failures: &[(String, String)]) -> String {
    failures.iter().fold(reason, |reason, (key, error)| {
        format!("{reason}; release of {key} failed: {error}")
    })
}
