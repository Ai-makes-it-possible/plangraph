//! Persist exact per-item receipts and the review transition in Keeper's writer transaction.
use super::{proved, refused, Object, Python, Result};
use crate::keeper_outbox::part_credit::{digest, Request, Verdict, VERB};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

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
    let prepared = if request.negative() || receipt(py, store, &request.receipt_id())?.is_some() {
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
    if let Some(saved) = receipt(py, store, &id)? {
        if saved["request_hash"] != fingerprint {
            return refused(
                py,
                "conflict",
                "part reconciliation is already bound to other evidence",
            );
        }
        let Some(reply) = saved["result"]
            .as_str()
            .and_then(|value| serde_json::from_str::<Value>(value).ok())
        else {
            return refused(
                py,
                "unavailable",
                "stored part reconciliation receipt is unreadable",
            );
        };
        return py.json(&reply["receipt"]).map(Some);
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
    let binding =
        py.json(&json!({"epoch":request.epoch,"round":request.round,"head":request.head}))?;
    if call(store, "_assert_unlocked", &[&item])?.is_none()
        || call(store, "_check_seat_round", &[&item, &binding])?.is_none()
    {
        return Ok(None);
    }
    let item_model: Value = item.decode_json()?;
    if item_model["review_tier"] == "none" {
        return refused(py, "conflict", "item review policy requires a decision");
    }
    let now = store.method("now", &[])?;
    let accepted = if request.negative() {
        if !apply_negative(py, store, principal, request, &item, &now)? {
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
        let ids = store.method("_verified_evidence_ids", &[&item])?;
        if !ids.method("__eq__", &[&prepared.ids])?.truth()?
            || item_model["claimed_by"] != prepared.holders.0
            || item_model["delegate"] != prepared.holders.1
            || store.method("_round_verdicts", &[&item])?.truth()?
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

/// Invoke an existing guard while allowing the HTTP layer to preserve its refusal.
fn call<'py>(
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
    let row = store
        .attr("conn")?
        .method("execute", &[&sql, &params])?
        .method("fetchone", &[])?;
    if !row.truth()? {
        return Ok(None);
    }
    py.module("builtins")?
        .attr("dict")?
        .call(&[&row], &[])?
        .decode_json()
        .map(Some)
}

/// Construct the existing family-gate input from an authenticated and proved source.
fn source_principal<'py>(
    py: &'py Python,
    item: &Value,
    family: &str,
    run: &str,
) -> Result<Object<'py>> {
    py.module("plangraph.keeper.auth")?.attr("Principal")?.call(
        &[
            &py.text(run)?,
            &py.text("reviewer")?,
            &py.json(&json!([item["project"]]))?,
            &py.text(family)?,
        ],
        &[],
    )
}

/// Apply the normal change-request transition under the existing writer fence.
fn apply_negative<'py>(
    py: &'py Python,
    store: &Object<'py>,
    dispatcher: &Object<'py>,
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
                &dispatcher.attr("name")?,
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

/// Apply existing proof, family, coverage, and live-evidence rules before closing.
fn apply_pass<'py>(
    py: &'py Python,
    store: &Object<'py>,
    dispatcher: &Object<'py>,
    request: &Request,
    item: &Object<'py>,
    model: &Value,
    now: &Object<'py>,
) -> Result<Option<Value>> {
    let key = py.text(&request.key)?;
    let Some(ctx) = call(store, "_ctx", &[item, now])? else {
        return Ok(None);
    };
    let advanced = model["review_tier"] == "high";
    if store
        .method("_card_requires_non_anthropic_seats", &[item])?
        .truth()?
        && request
            .families
            .iter()
            .filter(|family| family.family != "anthropic")
            .count()
            < 2
    {
        refused(py, "coverage", "insufficient non-anthropic seat families")?;
        return Ok(None);
    }
    let auth = py.module("plangraph.keeper.auth")?;
    let mut events = Vec::new();
    for family in &request.families {
        if family
            .source_run_ids
            .iter()
            .any(|run| model["claimed_by"] == run.as_str() || model["delegate"] == run.as_str())
        {
            refused(py, "same_principal", "a part reviewer is the item's holder")?;
            return Ok(None);
        }
        let reviewer = source_principal(py, model, &family.family, &family.source_run_ids[0])?;
        if call(store, "_reviewer_family_ok", &[&reviewer, item, &ctx])?.is_none() {
            return Ok(None);
        }
        let canonical = auth.method("norm_family", &[&py.text(&family.family)?])?;
        events.push((reviewer, json!({"reviewer":family.source_run_ids[0],"family":canonical.decode_json::<Value>()?,
            "ok":true,"epoch":request.epoch,"round":request.round,"head":request.head,
            "seat_run":family.source_run_ids[0],"source_run_ids":family.source_run_ids,"delivery_id":family.delivery_id})));
    }
    let Some((final_reviewer, _)) = events.last() else {
        return Err("missing required reviewers".into());
    };
    let prior = py.json(
        &events[..events.len() - 1]
            .iter()
            .map(|(_, event)| event)
            .collect::<Vec<_>>(),
    )?;
    let need = py.int(if advanced { 2 } else { 1 })?;
    let sensitive = py.json(&advanced)?;
    // The legacy gate has keyword-only arguments. Preserve its refusal without changing it.
    let coverage = store.attr("_check_coverage")?.call(
        &[final_reviewer, item, &prior],
        &[("need", &need), ("sensitive", &sensitive), ("now", now)],
    );
    if coverage.is_err() {
        refused(
            py,
            "coverage",
            "part reconciliation lacks required writer family coverage",
        )?;
        return Ok(None);
    }
    let name = py.text("review_verdict")?;
    for (_, event) in &events {
        if call(
            store,
            "_append",
            &[dispatcher, &key, &name, &py.json(event)?, now],
        )?
        .is_none()
        {
            return Ok(None);
        }
    }
    let count = py.int(request.families.len() as _)?;
    let reason = py.text("split review passed")?;
    if call(
        store,
        "_pass",
        &[dispatcher, &key, &reason, item, now, &count],
    )?
    .is_none()
    {
        return Ok(None);
    }
    let runs: BTreeSet<_> = request
        .families
        .iter()
        .flat_map(|family| &family.source_run_ids)
        .collect();
    Ok(Some(
        json!({"head":request.head,"accepted_at":now.decode_json::<f64>()?,"seat_runs":runs}),
    ))
}
