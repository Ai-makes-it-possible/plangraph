//! Read persisted reconciliation receipts with the existing all-project authority.
use super::{invoke, refused, Object, Python, Raw, Result};
use crate::keeper_outbox::part_credit::{digest, Request, VERB};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    project: String,
    since: u64,
    until: u64,
}

/// Read back protected, durable receipts through the normal authenticated Keeper route.
pub(super) unsafe extern "C" fn read(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let role = py.decode(&principal.attr("role")?)?;
        if !matches!(role.as_str(), "router" | "spawner" | "system")
            || principal.attr("projects")?.truth()?
        {
            return refused(
                py,
                "forbidden",
                "part receipt coverage requires all-project access",
            );
        }
        if store
            .attr("_check_principal")?
            .call_preserving_error(&[&principal], || Ok(()))?
            .is_none()
        {
            return Ok(None);
        }
        let window: Window = match args.tuple_at(2)?.decode_json() {
            Ok(value) => value,
            Err(_) => return refused(py, "validation", "invalid part receipt window"),
        };
        if window.since >= window.until
            || window.until > 253402300799
            || window.until - window.since > 31 * 86400
            || !pg_worker_core::run::record::valid_item_key(&format!("{}:WINDOW", window.project))
            || window.project.contains(':')
        {
            return refused(
                py,
                "validation",
                "expected a project and a receipt window of at most 31 days",
            );
        }
        let Some(response) = window_rows(py, &store, &window)? else {
            return Ok(None);
        };
        let seal = digest(&serde_json::to_vec(&response).map_err(|error| error.to_string())?);
        py.json(&json!({"window":response,"digest":seal})).map(Some)
    })
}

/// Project the immutable request, receipt, and actual run contributors from the store.
fn window_rows(py: &Python, store: &Object<'_>, window: &Window) -> Result<Option<Value>> {
    let start = store.method("_iso", &[&py.json(&window.since)?])?;
    let end = store.method("_iso", &[&py.json(&window.until)?])?;
    let project = py.text(&window.project)?;
    let params = py.arguments(&[
        &py.text(VERB)?,
        &project,
        &start,
        &end,
        &project,
        &start,
        &end,
    ])?;
    let sql = py.text(
        "WITH receipts AS (
            SELECT o.entry_id,o.result,o.seen_at FROM op_receipts o JOIN items i ON i.key=o.key
            WHERE o.verb=? AND i.project=? AND o.seen_at>=? AND o.seen_at<?
            ORDER BY o.seen_at,o.entry_id LIMIT 2001
        ), snapshot AS (
            SELECT (SELECT MAX(seq) FROM events) AS revision,
                EXISTS(SELECT 1 FROM op_receipts o JOIN items i ON i.key=o.key
                WHERE o.verb='seat_outcome' AND i.project=? AND o.seen_at>=? AND o.seen_at<?) AS legacy
        )
        SELECT receipts.*,snapshot.* FROM snapshot LEFT JOIN receipts ON true
        ORDER BY receipts.seen_at,receipts.entry_id",
    )?;
    let Some(cursor) = super::store::call(&store.attr("conn")?, "execute", &[&sql, &params])?
    else {
        return Ok(None);
    };
    let Some(rows) = super::store::call(&cursor, "fetchall", &[])? else {
        return Ok(None);
    };
    let mut records = Vec::new();
    let mut revision = Value::Null;
    let mut complete = true;
    let count = rows.method("__len__", &[])?.decode_json::<usize>()?;
    for index in 0..count.min(2000) {
        let record = rows.method("__getitem__", &[&py.int(index as _)?])?;
        let record: Value = py
            .module("builtins")?
            .attr("dict")?
            .call(&[&record], &[])?
            .decode_json()?;
        revision = record["revision"].clone();
        complete &= record["legacy"] != true;
        if record["entry_id"].is_null() {
            continue;
        }
        let Some(saved) = record["result"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        else {
            complete = false;
            continue;
        };
        let Ok(request) = serde_json::from_value::<Request>(saved["request"].clone()) else {
            complete = false;
            continue;
        };
        if request.validate().is_err()
            || request.check_receipt(&saved["receipt"]).is_err()
            || (record["entry_id"] != request.receipt_id()
                && !request
                    .addition_id()
                    .is_ok_and(|id| record["entry_id"] == id.as_str()))
        {
            complete = false;
            continue;
        }
        records.push(
            json!({"source_ref":record["entry_id"],"seen_at":record["seen_at"],
            "request":request,"receipt":saved["receipt"]}),
        );
    }
    Ok(Some(
        json!({"version":1,"project":window.project,"since":window.since,"until":window.until,
        "complete":complete && count <= 2000,"source_revision":revision,"record_count":records.len(),
        "records":records}),
    ))
}
