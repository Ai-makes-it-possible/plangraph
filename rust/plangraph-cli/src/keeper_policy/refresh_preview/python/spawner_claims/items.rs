//! Keep run-bound ownership intact across changes to an item's lease epoch.
use super::super::claim_activity::last_claim_binding;
use super::{
    invoke, is_spawner, lease, method, refused, MethodDef, Object, Python, Raw, Result,
    ENABLED_MARKER, LEASE_ONLY,
};
use crate::keeper_policy::claim_activity::Claim;

pub(super) static LEASE_WRITE: MethodDef = method(c"native_spawner_lease_write", lease_write);

/// Keep the configured review reconciler from changing an item reserved for lease writes.
pub(in super::super) fn legacy_item(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    if !store.attr_or_none(ENABLED_MARKER)?.truth()? {
        return Ok(true);
    }
    require_legacy(py, store, item, "forbidden", LEASE_ONLY)
}

/// Return a final conflict to the completion sink and retain the reason in Keeper's audit.
pub(super) fn legacy_journal(py: &Python, store: &Object<'_>, item: &Object<'_>) -> Result<bool> {
    require_legacy(
        py,
        store,
        item,
        "conflict",
        "a run-bound or spawner-held claim bars completion journal entries",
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
    let Some(holder) = claim.claimed_by.as_deref() else {
        return Ok(true);
    };
    let Some(binding) = last_claim_binding(py, store, &claim)? else {
        return Ok(false);
    };
    if binding.is_none() {
        let Some(principal) = py
            .module("plangraph.keeper.auth")?
            .attr("get_principal")?
            .call_unprinted(&[&store.attr("conn")?, &py.text(holder)?], &[])?
        else {
            return Ok(false);
        };
        if !is_spawner(py, &principal)? {
            return Ok(true);
        }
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
    let enabled = store.attr_or_none(ENABLED_MARKER)?.truth()?;
    let name = py.decode(&principal.attr("name")?)?;
    if claim.claimed_by.as_deref() == Some(&name) {
        let Some(binding) = last_claim_binding(py, store, &claim)? else {
            return Ok(false);
        };
        match (binding, lease(principal)) {
            (None, _) if !enabled => return Ok(true),
            (Some(binding), Some(request))
                if binding.epoch == Some(claim.epoch) && binding.run_id == request.run_id =>
            {
                return Ok(true);
            }
            _ => {}
        }
    } else if !enabled {
        return Ok(true);
    }
    refused(
        py,
        "forbidden",
        &format!("{}: run_id does not own this claim epoch", claim.key),
    )?;
    Ok(false)
}
