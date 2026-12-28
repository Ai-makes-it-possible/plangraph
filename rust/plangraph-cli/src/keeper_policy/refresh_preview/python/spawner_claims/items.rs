//! Keep run-bound ownership intact across changes to an item's lease epoch.
use super::super::claim_activity::last_claim_binding;
use super::{
    invoke, is_spawner, lease, method, refused, MethodDef, Object, Python, Raw, Result, Verb,
    LEASE_ONLY, RUN_REQUIRED,
};
use crate::keeper_policy::claim_activity::Claim;
use pg_worker_core::review_split::RUN_BOUND_REVIEW_HOLDER;

pub(super) static LEASE_WRITE: MethodDef = method(c"native_spawner_lease_write", lease_write);

enum LeaseWrite {
    OriginalReply,
    BoundRenewal(String),
}

/// Refuse claimant writes on a run-bound spawner lease.
pub(in super::super) fn legacy_item(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    require_legacy(py, store, &item.decode_json()?, "forbidden", LEASE_ONLY)
}

/// Fence the claimant's journal with the sink's final conflict status.
pub(super) fn legacy_journal(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    require_legacy_for_holder(
        py,
        store,
        principal,
        item,
        "conflict",
        "a run-bound claim bars completion journal entries",
    )
}

/// Check split-review admission and delivery against the same run-bound holder restriction.
pub(in super::super) fn separate_dispatcher(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    require_legacy_for_holder(
        py,
        store,
        principal,
        item,
        "forbidden",
        &format!(
            "{RUN_BOUND_REVIEW_HOLDER}: use a separate dispatcher login to deliver split reviews of this item"
        ),
    )
}

/// Apply the run-bound restriction to actions which already authorize an independent principal.
fn require_legacy_for_holder(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    item: &Object<'_>,
    code: &str,
    message: &str,
) -> Result<bool> {
    let claim: Claim = item.decode_json()?;
    let login: String = py.decode(&principal.attr("name")?)?;
    if claim.claimed_by.as_deref() != Some(login.as_str()) {
        return Ok(true);
    }
    require_legacy(py, store, &claim, code, message)
}

/// A holder's recorded run survives an epoch advance for the purpose of fencing writes.
fn require_legacy(
    py: &Python,
    store: &Object<'_>,
    claim: &Claim,
    code: &str,
    message: &str,
) -> Result<bool> {
    match last_claim_binding(py, store, claim)? {
        Some(None) => return Ok(true),
        None => return Ok(false),
        Some(Some(_)) => {}
    }
    refused(py, code, message)?;
    Ok(false)
}

/// Check the run and epoch before the existing renewal or release mutation.
unsafe extern "C" fn lease_write(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        let Some(write) = check(py, &args.tuple_at(0)?, &principal, &args.tuple_at(2)?)? else {
            return Ok(None);
        };
        let reply = original.forward_preserving_error(&args, || Ok(()))?;
        if let (Some(reply), LeaseWrite::BoundRenewal(run_id)) = (reply.as_ref(), write) {
            reply.method("__setitem__", &[&py.text("run_id")?, &py.text(&run_id)?])?;
        }
        Ok(reply)
    })
}

/// Authorize the lease write and return a stored run only for a matching renewal.
fn check(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    item: &Object<'_>,
) -> Result<Option<LeaseWrite>> {
    if !is_spawner(py, principal)? {
        return Ok(Some(LeaseWrite::OriginalReply));
    }
    let claim: Claim = item.decode_json()?;
    let request = lease(principal);
    let name = py.decode(&principal.attr("name")?)?;
    let Some(binding) = last_claim_binding(py, store, &claim)? else {
        return Ok(None);
    };
    let reason = match (binding, request) {
        (None, Some(request)) if request.verb == Verb::HeartbeatBatch => {
            format!("{}: run_id does not own this claim epoch", claim.key)
        }
        (None, _) => return Ok(Some(LeaseWrite::OriginalReply)),
        (Some(_), None) => format!("{}: {RUN_REQUIRED}", claim.key),
        (Some(_), Some(request)) if request.run_id.is_empty() => {
            format!("{}: {RUN_REQUIRED}", claim.key)
        }
        (Some(binding), Some(request))
            if claim.claimed_by.as_deref() == Some(name.as_str())
                && binding.epoch == Some(claim.epoch)
                && binding.run_id == request.run_id =>
        {
            return Ok(Some(match request.verb {
                Verb::Heartbeat | Verb::HeartbeatBatch => LeaseWrite::BoundRenewal(binding.run_id),
                _ => LeaseWrite::OriginalReply,
            }));
        }
        _ => format!("{}: run_id does not own this claim epoch", claim.key),
    };
    refused(py, "forbidden", &reason)?;
    Ok(None)
}
