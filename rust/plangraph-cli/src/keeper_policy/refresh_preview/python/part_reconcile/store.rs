//! Persist exact per-item receipts and the review transition in Keeper's writer transaction.
use super::{proved, refused, Object, Python, Result};
use crate::keeper_outbox::part_credit::{digest, Request, Verdict, VERB};
use serde_json::{json, Value};
use std::path::Path;

#[path = "acceptance.rs"]
mod acceptance;
use acceptance::apply_pass;

struct Prepared<'py> {
    holders: (Value, Value),
    floor: Object<'py>,
    ids: Object<'py>,
}

/// Enter the original writer transaction and roll back on native or Python errors.
pub(super) fn apply<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    request: &Request,
    root: &Path,
) -> Result<Option<Object<'py>>> {
    if call(store, "_check_principal", &[principal])?.is_none() {
        return Ok(None);
    }
    let Some(saved) = receipt(py, store, &request.receipt_id())? else {
        return Ok(None);
    };
    let prepared = if request.negative() || !saved.is_null() {
        None
    } else {
        if !py.native(|| proved(root, request)) {
            return refused(py, "conflict", "protected part review proof is missing");
        }
        let Some(prepared) = prepare(py, store, request)? else {
            return Ok(None);
        };
        Some(prepared)
    };
    let none = py.module("builtins")?.attr("None")?;
    let abort = py.module("builtins")?.attr("RuntimeError")?;
    let fallback = py.arguments(&[&abort, &abort.call(&[], &[])?, &none])?;
    let transaction = store.method("_write", &[])?;
    let exit = transaction.attr("__exit__")?;
    if transaction
        .attr("__enter__")?
        .call_preserving_error(&[], || Ok(()))?
        .is_none()
    {
        return Ok(None);
    }
    match decision(py, store, principal, request, root, prepared.as_ref()) {
        Ok(Some(reply)) => {
            if exit
                .call_preserving_error(&[&none, &none, &none], || Ok(()))?
                .is_none()
            {
                return Ok(None);
            }
            Ok(Some(reply))
        }
        Ok(None) => py.unwind_error(&exit, &fallback),
        Err(error) => {
            py.rollback(&exit, &fallback);
            Err(error)
        }
    }
}

/// Warm the slow evidence verifiers before taking the Keeper writer fence.
fn prepare<'py>(
    py: &'py Python,
    store: &Object<'py>,
    request: &Request,
) -> Result<Option<Prepared<'py>>> {
    let key = py.text(&request.key)?;
    let Some(item) = call(store, "_get_or_refuse", &[&key])? else {
        return Ok(None);
    };
    if !check_binding(py, store, &item, request)? {
        return Ok(None);
    }
    let Some(floor) = call(store, "_landing_floor", &[&item])? else {
        return Ok(None);
    };
    if call(store, "_require_evidence", &[&item])?.is_none() {
        return Ok(None);
    }
    let now = store.method("now", &[])?;
    let Some(ids) = call(store, "_reverify_all", &[&item, &now, &floor])? else {
        return Ok(None);
    };
    let model: Value = item.decode_json()?;
    Ok(Some(Prepared {
        holders: (model["claimed_by"].clone(), model["delegate"].clone()),
        floor,
        ids,
    }))
}

/// Replay exact outcomes before trying to resolve a newly submitted result.
fn decision<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    request: &Request,
    root: &Path,
    prepared: Option<&Prepared<'py>>,
) -> Result<Option<Object<'py>>> {
    if call(store, "_check_principal", &[principal])?.is_none() {
        return Ok(None);
    }
    let id = request.receipt_id();
    let fingerprint = digest(&serde_json::to_vec(request).map_err(|error| error.to_string())?);
    let Some(saved) = receipt(py, store, &id)? else {
        return Ok(None);
    };
    if !saved.is_null() {
        if saved["request_hash"] == fingerprint {
            return replay(py, &saved);
        }
        let block = stored(&saved)
            .and_then(|row| serde_json::from_value::<Request>(row["request"].clone()).ok());
        if !block.is_some_and(|block| request.adds_to(&block)) {
            return other_evidence(py);
        }
        return add(py, store, principal, request, root, &fingerprint);
    }
    if !py.native(|| proved(root, request)) {
        return refused(
            py,
            "conflict",
            "protected roster and membership evidence does not prove this request",
        );
    }
    let key = py.text(&request.key)?;
    let Some(item) = call(store, "_get_or_refuse", &[&key])? else {
        return Ok(None);
    };
    if !check_binding(py, store, &item, request)? {
        return Ok(None);
    }
    let item_model: Value = item.decode_json()?;
    if request
        .families
        .iter()
        .flat_map(|family| &family.source_run_ids)
        .any(|run| {
            item_model["claimed_by"] == run.as_str()
                || item_model["delegate"] == run.as_str()
                || item_model["claimed_by"] == format!("run:{run}")
                || item_model["delegate"] == format!("run:{run}")
        })
    {
        return refused(py, "same_principal", "a part reviewer is the item's holder");
    }
    let now = store.method("now", &[])?;
    let accepted = if request.negative() {
        if !apply_negative(py, store, request, &item, &now)? {
            return Ok(None);
        }
        Value::Null
    } else {
        let Some(prepared) = prepared else {
            return refused(
                py,
                "conflict",
                "part review evidence changed before reconciliation",
            );
        };
        let Some(ids) = call(store, "_verified_evidence_ids", &[&item])? else {
            return Ok(None);
        };
        let Some(prior) = call(store, "_round_verdicts", &[&item])? else {
            return Ok(None);
        };
        if !ids.method("__eq__", &[&prepared.ids])?.truth()?
            || item_model["claimed_by"] != prepared.holders.0
            || item_model["delegate"] != prepared.holders.1
            || prior.truth()?
        {
            return refused(
                py,
                "conflict",
                "part evidence, holders or prior credit changed",
            );
        }
        item.method("__setitem__", &[&py.text("_live_floor")?, &prepared.floor])?;
        let Some(accepted) = apply_pass(py, store, principal, request, &item, &item_model, &now)?
        else {
            return Ok(None);
        };
        accepted
    };
    record(py, store, principal, request, &id, &fingerprint, accepted)
}

/// Record a later dissent beside the block, whose item transition already happened.
fn add<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    request: &Request,
    root: &Path,
    fingerprint: &str,
) -> Result<Option<Object<'py>>> {
    let id = request.addition_id().map_err(|error| error.to_string())?;
    let Some(saved) = receipt(py, store, &id)? else {
        return Ok(None);
    };
    if !saved.is_null() {
        if saved["request_hash"] != fingerprint {
            return other_evidence(py);
        }
        return replay(py, &saved);
    }
    if !py.native(|| proved(root, request)) {
        return refused(
            py,
            "conflict",
            "protected roster and membership evidence does not prove this request",
        );
    }
    record(py, store, principal, request, &id, fingerprint, Value::Null)
}

fn other_evidence(py: &Python) -> Result<Option<Object<'_>>> {
    refused(
        py,
        "conflict",
        "part reconciliation is already bound to other evidence",
    )
}

/// Whether this receipt identity already holds a block.
pub(super) fn blocked(py: &Python, store: &Object<'_>, id: &str) -> Result<Option<bool>> {
    Ok(receipt(py, store, id)?.map(|saved| {
        stored(&saved)
            .and_then(|row| serde_json::from_value::<Request>(row["request"].clone()).ok())
            .is_some_and(|block| block.negative())
    }))
}

/// The stored request and receipt of one durable row.
fn stored(saved: &Value) -> Option<Value> {
    serde_json::from_str(saved["result"].as_str()?).ok()
}

fn replay<'py>(py: &'py Python, saved: &Value) -> Result<Option<Object<'py>>> {
    let Some(reply) = stored(saved) else {
        return refused(
            py,
            "unavailable",
            "stored part reconciliation receipt is unreadable",
        );
    };
    py.json(&reply["receipt"]).map(Some)
}

/// Keep the exact request and its reply under one receipt identity.
fn record<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    request: &Request,
    id: &str,
    fingerprint: &str,
    accepted: Value,
) -> Result<Option<Object<'py>>> {
    let families: Vec<_> = request.families.iter().map(|family| json!({
        "family":family.family, "delivery_id":family.delivery_id, "source_run_ids":family.source_run_ids,
        "disposition": if family.verdict != Verdict::Pass { "changes_requested" }
            else if request.negative() { "recorded" } else { "passed" }
    })).collect();
    let reply = json!({"version":1,"key":request.key,"epoch":request.epoch,"round":request.round,
        "head":request.head,"head_acceptance":accepted,"families":families});
    let context = py.json(&json!([id, 0, VERB, fingerprint, request.key]))?;
    let saved = py.json(&json!({"request":request,"receipt":reply,"dispatcher":py.decode(&principal.attr("name")?)?}))?;
    if call(store, "_insert_receipt", &[&context, &saved])?.is_none() {
        return Ok(None);
    }
    py.json(&reply).map(Some)
}

/// Refuse ineligible rounds before I/O and recheck them under the writer fence.
fn check_binding(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    request: &Request,
) -> Result<bool> {
    let binding =
        py.json(&json!({"epoch":request.epoch,"round":request.round,"head":request.head}))?;
    if call(store, "_assert_unlocked", &[item])?.is_none()
        || call(store, "_check_seat_round", &[item, &binding])?.is_none()
    {
        return Ok(false);
    }
    let model: Value = item.decode_json()?;
    if model["review_tier"] == "none" {
        refused(py, "conflict", "item review policy requires a decision")?;
        return Ok(false);
    }
    Ok(true)
}

/// Invoke an existing guard while allowing the HTTP layer to preserve its refusal.
pub(super) fn call<'py>(
    store: &Object<'py>,
    name: &str,
    args: &[&Object<'py>],
) -> Result<Option<Object<'py>>> {
    store.attr(name)?.call_preserving_error(args, || Ok(()))
}

/// Look up a B-tree-keyed durable receipt without re-running a state transition.
fn receipt(py: &Python, store: &Object<'_>, id: &str) -> Result<Option<Value>> {
    let sql = py.text("SELECT request_hash,result FROM op_receipts WHERE entry_id=? AND verb=?")?;
    let params = py.json(&[id, VERB])?;
    let Some(cursor) = call(&store.attr("conn")?, "execute", &[&sql, &params])? else {
        return Ok(None);
    };
    let Some(row) = call(&cursor, "fetchone", &[])? else {
        return Ok(None);
    };
    if !row.truth()? {
        return Ok(Some(Value::Null));
    }
    py.module("builtins")?
        .attr("dict")?
        .call(&[&row], &[])?
        .decode_json()
        .map(Some)
}

/// Apply the normal change-request transition under the existing writer fence.
fn apply_negative<'py>(
    py: &'py Python,
    store: &Object<'py>,
    request: &Request,
    item: &Object<'py>,
    now: &Object<'py>,
) -> Result<bool> {
    let key = py.text(&request.key)?;
    let model: Value = item.decode_json()?;
    let Some(dissent) = request
        .families
        .iter()
        .find(|family| family.verdict != Verdict::Pass)
    else {
        return Err("part reconciliation dissent missing".into());
    };
    let reviewer = py
        .module("plangraph.keeper.auth")?
        .attr("ScopedPrincipal")?
        .call(
            &[
                &py.text(&dissent.source_run_ids[0])?,
                &py.text("reviewer")?,
                &py.json(&json!([model["project"]]))?,
                &py.text(&dissent.family)?,
            ],
            &[("audit_role", &py.text("spawner")?)],
        )?;
    let reason = py.text("split review requested changes")?;
    let none = py.module("builtins")?.attr("None")?;
    let original = store.attr("_batch")?;
    if original.value != none.value {
        return Err("unexpected nested Keeper transaction".into());
    }
    // _write joins an existing batch transaction. The original negative path needs
    // that nested write behavior, while the outer writer owns the receipt and commit.
    let change = store.attr("_verdict_changes")?;
    store.set("_batch", &py.dict()?)?;
    change
        .call_preserving_error(&[&reviewer, &key, &reason, item, now, &none], || {
            store.set("_batch", &original)
        })
        .map(|value| value.is_some())
}
