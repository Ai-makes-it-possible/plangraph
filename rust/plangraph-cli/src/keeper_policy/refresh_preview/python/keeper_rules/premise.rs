//! Apply the relation clauses to what a claim counts as a newer decision, and count the claims
//! that were forced past the stale check.
use super::super::spec_prerequisites::{callback, kw_method};
use super::{MethodDef, Object, Python, Raw, Result};
use crate::keeper_policy::premise_relations::without_relations;
use serde_json::{json, Value};

static PREMISE: MethodDef = kw_method(c"native_premise_context", premise);
static ALERTS: MethodDef = kw_method(c"native_forced_claim_alerts", alerts);
pub(super) const HOOKS: [(&str, &MethodDef); 2] =
    [("_premise_context", &PREMISE), ("_alerts", &ALERTS)];

/// Whether `decision` still names `key` once its relation clauses are left out. The Keeper's
/// own book judges the rest of the row, with its lists and confirmations.
fn still_names<'py>(
    py: &'py Python,
    book: &Object<'py>,
    decision: &str,
    key: &str,
) -> Result<bool> {
    let evidence = py.module("plangraph.keeper.evidence_decisions")?;
    let cell_of = evidence.attr("_decision_cell")?;
    let rows: Vec<String> = book
        .method("__getitem__", &[&py.text("rows")?])?
        .method("__getitem__", &[&py.text(decision)?])?
        .decode_json()?;
    let mut related = false;
    let mut stripped = Vec::new();
    for row in rows {
        let cell = py.decode(&cell_of.call(&[&py.text(&row)?], &[])?)?;
        let rest = without_relations(&cell, key);
        related |= rest.is_some();
        let cell = rest.unwrap_or(cell);
        stripped.push(format!("| {decision} | - |{cell}| - | - |"));
    }
    if !related {
        return Ok(true);
    }
    let mut table = serde_json::Map::new();
    table.insert(decision.to_owned(), json!(stripped));
    let rest = evidence
        .attr("_build_book")?
        .call(&[&py.json(&Value::Object(table))?], &[])?;
    let only = py.module("builtins")?.attr("True")?;
    let naming = evidence
        .attr("decisions_naming")?
        .call(&[&rest, &py.text(key)?], &[("premise_only", &only)])?;
    naming.truth()
}

/// A decision that only defines or orders the item does not make its premise outdated.
unsafe extern "C" fn premise(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let Some(context) = call.forward()? else {
            return Ok(None);
        };
        let py = call.py;
        let field = py.text("newer_decisions")?;
        let newer: Vec<String> = context.method("__getitem__", &[&field])?.decode_json()?;
        if newer.is_empty() {
            return Ok(Some(context));
        }
        let key = py.decode(
            &call
                .get("item")?
                .method("__getitem__", &[&py.text("key")?])?,
        )?;
        let book = call
            .get("inputs")?
            .method("__getitem__", &[&py.text("book")?])?;
        let mut kept = Vec::new();
        for decision in newer {
            if still_names(py, &book, &decision, &key)? {
                kept.push(decision);
            }
        }
        context.method("__setitem__", &[&field, &py.json(&json!(kept))?])?;
        Ok(Some(context))
    })
}

/// Report how many claims passed the stale check with `force_stale` in the alert window.
unsafe extern "C" fn alerts(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let Some(report) = call.forward()? else {
            return Ok(None);
        };
        let py = call.py;
        let store = call.get("self")?;
        let now = call.get("now")?;
        let project: Option<String> = call.get("project")?.decode_json()?;
        let window: f64 = store.attr("alert_window_s")?.decode_json()?;
        let at = now.decode_json::<f64>()?;
        let since = store.method("_iso", &[&py.json(&json!(at - window))?])?;
        let select = py.text("SELECT key,payload FROM events WHERE type='claimed' AND ts>=?")?;
        let rows = store
            .attr("conn")?
            .raising("execute", &[&select, &py.arguments(&[&since])?])?
            .raising("fetchall", &[])?;
        let builtins = py.module("builtins")?;
        let count: usize = builtins.method("len", &[&rows])?.decode_json()?;
        let mut forced = 0;
        for index in 0..count {
            let row = rows.method("__getitem__", &[&py.json(&json!(index))?])?;
            let column = |name: &str| -> Result<String> {
                py.decode(&row.method("__getitem__", &[&py.text(name)?])?)
            };
            let inside = project.as_deref().is_none_or(|project| {
                column("key")
                    .ok()
                    .and_then(|key| key.split_once(':').map(|parts| parts.0 == project))
                    .unwrap_or(false)
            });
            let payload: Value = serde_json::from_str(&column("payload")?).unwrap_or(Value::Null);
            forced += usize::from(inside && !payload["force_stale"].is_null());
        }
        let total = py.json(&json!(forced))?;
        report.method("__setitem__", &[&py.text("force_stale_claims")?, &total])?;
        if forced > 0 {
            let days = (window / 86400.0).ceil();
            let noun = if forced == 1 { "claim" } else { "claims" };
            let finding = py.json(&json!({
                "ts": py.decode(&store.method("_iso", &[&now])?)?,
                "key": null,
                "code": "force_stale_claims",
                "msg": format!(
                    "{forced} {noun} passed the stale check with force_stale in the last {days} days"
                ),
            }))?;
            report
                .method("__getitem__", &[&py.text("findings")?])?
                .method("append", &[&finding])?;
        }
        Ok(Some(report))
    })
}
