//! Keep run-bound ownership intact across changes to an item's lease epoch.
use super::super::claim_activity::last_claim_binding;
use super::{
    invoke, is_spawner, lease, method, refused, MethodDef, Object, Python, Raw, Result, Verb,
    LEASE_ONLY, RUN_REQUIRED,
};
use crate::keeper_policy::claim_activity::Claim;

pub(super) static LEASE_WRITE: MethodDef = method(c"native_spawner_lease_write", lease_write);

/// Keep the configured review reconciler from changing an item reserved for lease writes.
pub(in super::super) fn legacy_item(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    require_legacy(py, store, item, "forbidden", LEASE_ONLY)
}

/// Return a final conflict to the completion sink and retain the reason in Keeper's audit.
pub(super) fn legacy_journal(py: &Python, store: &Object<'_>, item: &Object<'_>) -> Result<bool> {
    require_legacy(
        py,
        store,
        item,
        "conflict",
        "a run-bound claim bars completion journal entries",
    )
}

/// A holder's recorded run survives an epoch advance for the purpose of fencing writes.
fn require_legacy(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    code: &str,
    message: &str,
) -> Result<bool> {
    let claim: Claim = item.decode_json()?;
    match last_claim_binding(py, store, &claim)? {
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
        if !check(
            py,
            &args.tuple_at(0)?,
            &args.tuple_at(1)?,
            &args.tuple_at(2)?,
        )? {
            return Ok(None);
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Confirm the login and run against the current epoch inside the caller's transaction.
fn check(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    if !is_spawner(py, principal)? {
        return Ok(true);
    }
    let claim: Claim = item.decode_json()?;
    let request = lease(principal);
    let name = py.decode(&principal.attr("name")?)?;
    let Some(binding) = last_claim_binding(py, store, &claim)? else {
        return Ok(false);
    };
    let reason = match (binding, request) {
        (None, Some(request)) if request.verb == Verb::HeartbeatBatch => {
            format!("{}: run_id does not own this claim epoch", claim.key)
        }
        (None, _) => return Ok(true),
        (Some(_), None) => format!("{}: {RUN_REQUIRED}", claim.key),
        (Some(_), Some(request)) if request.run_id.is_empty() => {
            format!("{}: {RUN_REQUIRED}", claim.key)
        }
        (Some(binding), Some(request))
            if claim.claimed_by.as_deref() == Some(name.as_str())
                && binding.epoch == Some(claim.epoch)
                && binding.run_id == request.run_id =>
        {
            return Ok(true);
        }
        _ => format!("{}: run_id does not own this claim epoch", claim.key),
    };
    refused(py, "forbidden", &reason)?;
    Ok(false)
}
