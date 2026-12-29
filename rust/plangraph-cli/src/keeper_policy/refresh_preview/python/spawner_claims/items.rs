//! Keep run-bound ownership intact across changes to an item's lease epoch.
use super::super::claim_activity::last_claim_binding;
use super::{
    invoke, is_dict, is_spawner, is_string, lease, method, refused, MethodDef, Object, Python, Raw,
    Result, Verb, LEASE, LEASE_ONLY, RUN_REQUIRED,
};
use crate::keeper_policy::claim_activity::Claim;
use std::cell::RefCell;

pub(super) static LEASE_WRITE: MethodDef = method(c"native_spawner_lease_write", lease_write);
pub(super) static LEASE_EPOCH: MethodDef = method(c"native_spawner_lease_epoch", lease_epoch);
pub(super) static SHOW_CLAIM: MethodDef = method(c"native_spawner_claim_show", show_claim);
pub(super) static JOURNAL_RUN: MethodDef = method(c"native_spawner_record_run", record_run);
pub(super) static JOURNAL_ITEM: MethodDef = method(c"native_spawner_journal_item", journal_item);

struct Journal {
    principal: String,
    run_id: Option<String>,
}

thread_local! {
    static JOURNAL: RefCell<Option<Journal>> = const { RefCell::new(None) };
}

enum LeaseWrite {
    OriginalReply,
    BoundRenewal(String),
}

/// Show the current run, or mark a stored binding that cannot authorize this epoch.
unsafe extern "C" fn show_claim(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let claim: Claim = reply.decode_json()?;
        if matches!(claim.state.as_str(), "claimed" | "in_review") {
            let Some(binding) = last_claim_binding(py, &args.tuple_at(0)?, &claim)? else {
                return Ok(None);
            };
            if let Some(binding) = binding {
                reply.method(
                    "__setitem__",
                    &[
                        &py.text("claim_run_id")?,
                        &py.json(&binding.run_at(claim.epoch))?,
                    ],
                )?;
            }
        }
        Ok(Some(reply))
    })
}

/// Carry the journal caller through the existing audited store operation.
unsafe extern "C" fn record_run(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        if !is_spawner(py, &principal)? {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let builtins = py.module("builtins")?;
        let run = args.tuple_at(3)?;
        let mut run_id = None;
        if is_dict(&builtins, &run)? {
            let id = run.method("get", &[&py.text("run_id")?])?;
            if is_string(&builtins, &id)? && id.method("isascii", &[])?.truth()? {
                run_id = Some(py.decode(&id)?);
            }
        }
        let previous = JOURNAL.replace(Some(Journal {
            principal: py.decode(&principal.attr("name")?)?,
            run_id,
        }));
        let reply = original.forward_preserving_error(&args, || Ok(()));
        JOURNAL.replace(previous);
        reply
    })
}

/// Check the holder before duplicate detection and again on the item read in the write transaction.
unsafe extern "C" fn journal_item(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        JOURNAL.with_borrow(|journal| {
            if let Some(journal) = journal {
                let claim: Claim = args.tuple_at(1)?.decode_json()?;
                if matches!(claim.state.as_str(), "claimed" | "in_review")
                    && claim.claimed_by.as_deref() == Some(journal.principal.as_str())
                {
                    let Some(binding) = last_claim_binding(py, &args.tuple_at(0)?, &claim)? else {
                        return Ok(None);
                    };
                    let run = binding
                        .as_ref()
                        .and_then(|binding| binding.run_at(claim.epoch));
                    if run.is_none() || run != journal.run_id.as_deref() {
                        return refused(
                            py,
                            "conflict",
                            &format!("{}: run_id does not own this claim epoch", claim.key),
                        );
                    }
                }
            }
            original.forward_preserving_error(&args, || Ok(()))
        })
    })
}

/// Refuse claimant writes on a run-bound spawner lease.
pub(in super::super) fn legacy_item(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    require_legacy(py, store, &item.decode_json()?, "forbidden", LEASE_ONLY)
}

/// Match batch heartbeat's exact integer check when the stored single lease is run-bound.
unsafe extern "C" fn lease_epoch(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let single = LEASE.with_borrow(|lease| {
            lease
                .as_ref()
                .is_some_and(|request| matches!(request.verb, Verb::Heartbeat | Verb::Release))
        });
        if single {
            let builtins = py.module("builtins")?;
            let epoch = args.tuple_at(2)?;
            if builtins.method("type", &[&epoch])?.value != builtins.attr("int")?.value
                && !require_legacy(
                    py,
                    &args.tuple_at(0)?,
                    &args.tuple_at(1)?.decode_json()?,
                    "validation",
                    "epoch must be an integer",
                )?
            {
                return Ok(None);
            }
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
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
                && binding.run_at(claim.epoch) == Some(request.run_id.as_str()) =>
        {
            return Ok(Some(match request.verb {
                Verb::Heartbeat | Verb::HeartbeatBatch => LeaseWrite::BoundRenewal(request.run_id),
                _ => LeaseWrite::OriginalReply,
            }));
        }
        _ => format!("{}: run_id does not own this claim epoch", claim.key),
    };
    refused(py, "forbidden", &reason)?;
    Ok(None)
}
