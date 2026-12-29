//! Keep run-bound ownership intact across changes to an item's lease epoch.
use super::super::claim_activity::{last_acquisition, last_claim_binding};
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
    input: Raw,
}

thread_local! {
    static JOURNAL: RefCell<Option<Journal>> = const { RefCell::new(None) };
}

enum LeaseWrite {
    OriginalReply,
    BoundRenewal(String),
}

/// Show the acquiring run and whether the acquisition verifies this epoch.
unsafe extern "C" fn show_claim(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        project_claim(py, &args.tuple_at(0)?, reply)
    })
}

/// Add the same acquisition evidence to a full or compact item read.
pub(in super::super) fn project_claim<'py>(
    py: &'py Python,
    store: &Object<'py>,
    reply: Object<'py>,
) -> Result<Option<Object<'py>>> {
    let claim: Claim = reply.decode_json()?;
    if matches!(claim.state.as_str(), "claimed" | "in_review") {
        let Some(binding) = last_acquisition(py, store, &claim)? else {
            return Ok(None);
        };
        if let Some(binding) = binding {
            if binding.has_run_field() {
                reply.method(
                    "__setitem__",
                    &[
                        &py.text("claim_run_id")?,
                        &py.json(&binding.run_at(claim.epoch))?,
                    ],
                )?;
            }
            if binding.verifies_epoch(claim.epoch) {
                reply.method(
                    "__setitem__",
                    &[&py.text("claim_binding_epoch")?, &py.json(&claim.epoch)?],
                )?;
            }
        }
    }
    Ok(Some(reply))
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
            input: run.value,
        }));
        let reply = original.forward_preserving_error(&args, || Ok(()));
        JOURNAL.replace(previous);
        reply
    })
}

impl Journal {
    /// Allow completion metadata and review facts from a run other than the bound run.
    fn allows_foreign_run(&self, py: &Python) -> Result<bool> {
        // The outer record_run callback holds the input through both item checks.
        unsafe { (py.0.incref)(self.input) };
        let input = py.object(self.input, "journal run input")?;
        let runs = py.module("plangraph.keeper.store_runs")?;
        let refused = runs.attr("Refused")?;
        let Some(run) = runs
            .attr("normalise_run")?
            .call_preserving_error(&[&input], || Ok(()))?
        else {
            if py.clear_if(&refused) {
                return Ok(false);
            }
            return Err("Keeper could not normalize the journal run".into());
        };

        let builtins = py.module("builtins")?;
        let fields: Vec<String> = builtins.method("list", &[&run])?.decode_json()?;
        for field in fields {
            match field.as_str() {
                "run_id" | "phase" | "rc" | "item_key" | "seats" => {}
                "writer"
                    if run.method("get", &[&py.text("writer")?])?.value
                        == builtins.attr("None")?.value => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
}

/// Check a holder's stored binding before duplicate detection and inside the write transaction.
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
                    if let Some(binding) = binding {
                        let allowed = match binding.run_at(claim.epoch) {
                            Some(run) => {
                                journal.run_id.as_deref() == Some(run)
                                    || journal.allows_foreign_run(py)?
                            }
                            None => false,
                        };
                        if !allowed {
                            return refused(
                                py,
                                "conflict",
                                &format!("{}: run_id does not own this claim epoch", claim.key),
                            );
                        }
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
