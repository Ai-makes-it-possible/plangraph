//! The router closes declared open decision-only items and answers questions by decision ID.
use super::{
    batch::{invoke, method},
    decision_reads::{field, says, text, warm_question_answer},
    delivery::refused,
    MethodCall, MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};
use std::ptr;

#[cfg(test)]
#[path = "decision_close_tests.rs"]
mod tests;

static CLOSE: MethodDef = MethodDef {
    name: c"native_close_on_decision".as_ptr(),
    call: MethodCall {
        keywords: close_on_decision,
    },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};
static RUN: MethodDef = method(c"native_direct_close", direct_close);
static COMMIT: MethodDef = method(c"native_direct_close_commit", commit);

impl Python {
    /// Handle the router's open-item and question closes ahead of the store's claimed route.
    pub(in super::super) fn bind_direct_decision_close(&self, store: &Object<'_>) -> Result<()> {
        let original = store.attr_or_none("close_on_decision")?;
        if !original.truth()? {
            return Ok(()); // a Store without the route has nothing to take ahead of
        }
        store.set(
            "close_on_decision",
            &self.scoped_callable(&CLOSE, &original)?,
        )
    }
}

/// Run a Python call and leave its refusal pending; `None` when it raised.
fn run<'py>(callable: &Object<'py>, args: &[&Object<'py>]) -> Result<Option<Object<'py>>> {
    callable.call_preserving_error(args, || Ok(()))
}

/// Route the router's decision reference to the question answer or open-item close.
unsafe extern "C" fn close_on_decision(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let options = py.dict()?;
        if !kwargs.is_null() {
            unsafe { (py.0.incref)(kwargs) };
            options.method("update", &[&py.object(kwargs, "close keywords")?])?;
        }
        let option = |name: &str| options.method("get", &[&py.text(name)?]);
        let count = unsafe { (py.0.tuple_size)(args.value) };
        let batch = if count > 2 {
            args.tuple_at(2)?
        } else {
            option("batch_ref")?
        };
        let decision = option("decision_ref")?;
        let principal = args.tuple_at(0)?;
        let store = original.attr("__self__")?;
        let eligible = batch.value == py.module("builtins")?.attr("None")?.value
            && says(py, &principal.attr("role")?, "router")?
            && text(py, &decision)?.as_deref().is_some_and(is_decision_id);
        if !eligible {
            return original.forward_keywords(&args, kwargs);
        }
        let key = args.tuple_at(1)?;
        let Some(item) = run(&store.attr("_item")?, &[&key])? else {
            return Ok(None);
        };
        if says(py, &field(py, &item, "kind")?, "question")? {
            let reference = py.text(&format!("See decision {}.", py.decode(&decision)?))?;
            warm_question_answer(py, &store)?;
            return run(
                &store.attr("answer")?,
                &[&principal, &key, &reference, &decision],
            );
        }
        if !says(py, &field(py, &item, "state")?, "open")? {
            return original.forward_keywords(&args, kwargs);
        }
        let data = py.arguments(&[&store, &principal, &key, &decision])?;
        let close = py.scoped_callable(&RUN, &data)?;
        run(
            &store.attr("_run")?,
            &[&principal, &py.text("close_on_decision")?, &key, &close],
        )
    })
}

/// `D-` and at least four digits: the id of a protected log row, never a path or a ref.
fn is_decision_id(value: &str) -> bool {
    value
        .strip_prefix("D-")
        .is_some_and(|number| number.len() >= 4 && number.bytes().all(|b| b.is_ascii_digit()))
}

/// What keeps `item` from a close without a claim, one missing piece per refusal.
fn undeclared(py: &Python, item: &Object<'_>) -> Result<Option<String>> {
    let key = text(py, &field(py, item, "key")?)?.unwrap_or_else(|| "?".into());
    let tier = field(py, item, "review_tier")?;
    if !says(py, &tier, "none")? {
        let tier: Value = tier.decode_json()?;
        return Ok(Some(format!(
            "{key} has review_tier {tier}; a close without a claim needs review_tier 'none'"
        )));
    }
    let kinds: Value = field(py, item, "evidence_kinds")?.decode_json()?;
    if kinds != json!(["decision"]) {
        return Ok(Some(format!(
            "{key} has evidence_kinds {kinds}; a close without a claim needs evidence_kinds [\"decision\"]"
        )));
    }
    Ok(None)
}

/// Refuse an item whose dependencies would also refuse its claim.
fn blocked<'py>(py: &'py Python, store: &Object<'py>, item: &Object<'py>) -> Result<Option<bool>> {
    let Some(train) = run(&store.attr("_claim_train_for")?, &[item])? else {
        return Ok(None);
    };
    if train.value != py.module("builtins")?.attr("False")?.value {
        return Ok(Some(false));
    }
    let key = item.method("__getitem__", &[&py.text("key")?])?;
    let index = store.method("_item_neighborhood", &[item])?;
    let facts = store.method("_not_open_facts", &[item, &index])?;
    refused(
        py,
        "bad_state",
        &format!(
            "{} has unfinished dependencies: {}",
            py.decode(&key)?,
            py.decode(&facts)?
        ),
    )?;
    Ok(None)
}

/// Read the protected row and prove it outside the write lock, then commit under it.
unsafe extern "C" fn direct_close(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let (store, principal) = (data.tuple_at(0)?, data.tuple_at(1)?);
        let (key, decision) = (data.tuple_at(2)?, data.tuple_at(3)?);
        let now = args.tuple_at(0)?;
        let id = py.decode(&decision)?;
        let Some(item) = run(&store.attr("_get_or_refuse")?, &[&key])? else {
            return Ok(None);
        };
        // A claim or a change to question kind since routing needs a fresh dispatch.
        if !says(py, &field(py, &item, "state")?, "open")?
            || says(py, &field(py, &item, "kind")?, "question")?
        {
            return refused(py, "conflict", "item row changed during close");
        }
        if let Some(why) = undeclared(py, &item)? {
            return refused(py, "bad_state", &why);
        }
        if blocked(py, &store, &item)?.is_none() {
            return Ok(None);
        }
        let close = py.module("plangraph.keeper.store_decision_close")?;
        let digest = close.method("_item_digest", &[&item])?;
        let Some(found) = run(&close.attr("_row")?, &[&store, &item, &now, &decision])? else {
            return Ok(None);
        };
        let row = found.tuple_at(1)?;
        let decisions = py.module("plangraph.keeper.evidence_decisions")?;
        let cell = decisions.method("_decision_cell", &[&row])?;
        let scope: Value = decisions
            .method("close_commit_scope", &[&cell])?
            .decode_json()?;
        let own = text(py, &field(py, &item, "key")?)?.ok_or("item has no key")?;
        if scope.get(&own) != Some(&Value::Null) {
            return refused(
                py,
                "evidence_unverified",
                &format!("decision row has no `Closes: {own}` token"),
            );
        }
        // The verifier reads the decisions repository, never the store.
        let outside = py
            .module("plangraph.keeper.timing")?
            .method("outside_request_lock", &[])?;
        let verify = py.module("functools")?.attr("partial")?.call(
            &[
                &store.attr("_verify_evidence")?,
                &item,
                &py.text("decision")?,
                &py.json(&json!({"id": id}))?,
                &now,
            ],
            &[],
        )?;
        let Some(verify) = run(&outside, &[&verify])? else {
            return Ok(None);
        };
        let Some(proof) = run(&verify, &[])? else {
            return Ok(None);
        };
        if !proof.attr("ok")?.truth()? {
            let detail = py.decode(&proof.attr("detail")?)?;
            return refused(py, "evidence_unverified", &detail);
        }
        let Some(floor) = run(&store.attr("_landing_floor")?, &[&item])? else {
            return Ok(None);
        };
        let data = py.arguments(&[
            &store, &principal, &key, &decision, &now, &digest, &found, &proof, &floor,
        ])?;
        let body = py.scoped_callable(&COMMIT, &data)?;
        // Keeper's write block as a decorator: a refusal inside rolls the evidence back.
        let write = store.method("_write", &[])?;
        let Some(guarded) = run(&write, &[&body])? else {
            return Ok(None);
        };
        run(&guarded, &[])
    })
}

/// Record the evidence and the close in one transaction, on the item the row was read for.
unsafe extern "C" fn commit(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, _| {
        let (store, principal, key) = (data.tuple_at(0)?, data.tuple_at(1)?, data.tuple_at(2)?);
        let (decision, now, digest) = (data.tuple_at(3)?, data.tuple_at(4)?, data.tuple_at(5)?);
        let (found, proof, floor) = (data.tuple_at(6)?, data.tuple_at(7)?, data.tuple_at(8)?);
        let id = py.decode(&decision)?;
        let Some(item) = run(&store.attr("_get_or_refuse")?, &[&key])? else {
            return Ok(None);
        };
        let close = py.module("plangraph.keeper.store_decision_close")?;
        if py.decode(&close.method("_item_digest", &[&item])?)? != py.decode(&digest)? {
            return refused(py, "conflict", "item row changed during close");
        }
        if run(&store.attr("_assert_unlocked")?, &[&item])?.is_none()
            || blocked(py, &store, &item)?.is_none()
        {
            return Ok(None);
        }
        let reference = py.json(&json!({"id": id}))?;
        let evidence = py.text("decision")?;
        let record = [&principal, &item, &evidence, &reference, &now, &proof];
        if run(&store.attr("_record_evidence")?, &record)?.is_none() {
            return Ok(None);
        }
        let own = item.method("__getitem__", &[&py.text("key")?])?;
        let row = [&store, &own, &item, &decision, &found.tuple_at(1)?];
        let Some(row_sha) = run(&close.attr("_proof")?, &row)? else {
            return Ok(None);
        };
        let pinned = py.module("builtins")?.method("dict", &[&item])?;
        pinned.method("__setitem__", &[&py.text("_live_floor")?, &floor])?;
        if run(&store.attr("_require_live_evidence")?, &[&pinned])?.is_none() {
            return Ok(None);
        }
        let epoch = item.method("__getitem__", &[&py.text("epoch")?])?;
        let update = py.arguments(&[
            &principal.attr("name")?,
            &store.method("_iso", &[&now])?,
            &own,
            &epoch,
        ])?;
        let sql = py.text(
            "UPDATE items SET state='done', reviewer=?, updated_at=? WHERE key=? AND epoch=?",
        )?;
        let conn = store.attr("conn")?;
        let Some(cursor) = run(&conn.attr("execute")?, &[&sql, &update])? else {
            return Ok(None);
        };
        let guard = [&cursor, &own, &py.text("open")?, &epoch];
        if run(&store.attr("_race_guard")?, &guard)?.is_none()
            || run(
                &store.attr("_exec_clear")?,
                &[&conn, &own, &principal, &now],
            )?
            .is_none()
        {
            return Ok(None);
        }
        let payload = py.json(&json!({
            "decision_ref": id, "decision_ids": [id],
            "row_sha256": py.decode(&row_sha)?,
            "decision_commit_sha": py.decode(&found.tuple_at(0)?)?,
        }))?;
        let event = [
            &principal,
            &own,
            &py.text("closed_on_decision")?,
            &payload,
            &now,
        ];
        if run(&store.attr("_append")?, &event)?.is_none() {
            return Ok(None);
        }
        let result = py.module("builtins")?.method("dict", &[&payload])?;
        result.method("__setitem__", &[&py.text("key")?, &own])?;
        result.method("__setitem__", &[&py.text("state")?, &py.text("done")?])?;
        Ok(Some(result))
    })
}
