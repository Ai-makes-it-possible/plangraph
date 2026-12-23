//! Finish md-sync's held decision-only closes inside Keeper's own `apply_ops` batch. The added
//! ops are the ordinary verbs, so every check of the store still decides.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::decision_sync::{held, reason, with_close, Held};
use serde_json::{json, Value};
use std::{collections::BTreeSet, ptr};

#[cfg(test)]
#[path = "decision_sync_tests.rs"]
mod tests;

static APPLY: MethodDef = method(c"native_apply_ops", apply_ops);
const INSTALLED: &str = "_native_decision_sync";

impl Python {
    /// Wrap the batch verb once per interpreter.
    pub(in super::super) fn bind_decision_sync(&self) -> Result<()> {
        let routes = self.module("plangraph.keeper.api_routes")?;
        if !routes.attr_or_none(INSTALLED)?.truth()? {
            let verbs = routes.attr("ROUTER_VERBS")?;
            let name = self.text("apply_ops")?;
            let verb = verbs.method("__getitem__", &[&name])?;
            verbs.method(
                "__setitem__",
                &[&name, &self.scoped_callable(&APPLY, &verb)?],
            )?;
            routes.set(INSTALLED, &self.module("builtins")?.attr("True")?)?;
        }
        Ok(())
    }

    /// Clear the pending exception and return its text.
    fn take_error(&self) -> String {
        let (mut kind, mut value, mut traceback) =
            (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        unsafe {
            (self.0.fetch_error)(&mut kind, &mut value, &mut traceback);
            if !kind.is_null() {
                (self.0.normalize_error)(&mut kind, &mut value, &mut traceback);
            }
        }
        let text = (!value.is_null())
            .then(|| self.object(value, "exception").ok())
            .flatten()
            .and_then(|error| {
                let text = self.module("builtins").ok()?.method("str", &[&error]);
                self.decode(&text.ok()?).ok()
            });
        for object in [kind, traceback] {
            if !object.is_null() {
                unsafe { (self.0.decref)(object) };
            }
        }
        text.unwrap_or_else(|| "unreadable refusal".into())
    }
}

unsafe extern "C" fn apply_ops(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        let role: Value = principal.attr("role")?.decode_json()?;
        let input: Value = body.decode_json()?;
        let (Some(ops), true) = (
            input["ops"].as_array(),
            role == "router" && input["batch"] == "md-sync",
        ) else {
            return original.forward_preserving_error(&args, || Ok(()));
        };
        let held = held(ops);
        if held.is_empty() {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let store = args.tuple_at(0)?;
        let need = args.tuple_at(3)?;
        let mut warnings = Vec::new();
        let mut adds = Vec::new();
        for entry in &held {
            match disposition(py, &store, ops, entry)? {
                Ok(Some(note)) => adds.push((entry, note)),
                Ok(None) => {}
                Err(why) => warnings.push(stays(&entry.key, &why)),
            }
        }
        let call = |ops: &[Value], dry: bool| -> Result<Option<Object<'_>>> {
            let mut input = input.clone();
            input["ops"] = json!(ops);
            if dry {
                input["dry_run"] = json!(true);
            }
            original
                .call_preserving_error(&[&store, &principal, &py.json(&input)?, &need], || Ok(()))
        };
        // Try the closes first: a refused one must leave md-sync's own batch as it was.
        while !adds.is_empty() {
            if call(&with_close(ops, &adds).0, true)?.is_some() {
                break;
            }
            let error = py.take_error();
            let error = error.lines().next().unwrap_or_default();
            let refused = adds.iter().position(|(entry, _)| names(error, &entry.key));
            match refused {
                Some(index) => warnings.push(stays(&adds.remove(index).0.key, error)),
                None => {
                    for (entry, _) in adds.drain(..) {
                        warnings.push(stays(&entry.key, error));
                    }
                }
            }
        }
        let (sent, added) = with_close(ops, &adds);
        let Some(reply) = call(&sent, false)? else {
            return Ok(None);
        };
        report(py, &reply, &added, ops.len(), warnings).map(Some)
    })
}

/// Whether a numbered refusal line names this item.
fn names(error: &str, key: &str) -> bool {
    error
        .split_whitespace()
        .any(|word| word.strip_suffix(':').is_some_and(|word| word == key))
}

fn stays(key: &str, why: &str) -> String {
    format!("{key} stays in review: {why}")
}

/// The note that lets the item close, `None` when nothing has to be added, or why it is held.
fn disposition(
    py: &Python,
    store: &Object<'_>,
    ops: &[Value],
    entry: &Held,
) -> Result<std::result::Result<Option<String>, String>> {
    let row = store.method("_item", &[&py.text(&entry.key)?])?;
    let mut item: Value = row.decode_json()?;
    if item.is_null() {
        return Ok(Ok(None));
    }
    // Only what was declared before this batch counts: md-sync may rewrite kinds and tier itself.
    let declared = item["kind"] != "operator_task"
        && item["state"] == "open"
        && item["review_tier"] == "none"
        && item["evidence_kinds"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().all(|k| k == "decision" || k == "any"));
    if !declared {
        return Ok(Err(format!(
            "not a declared decision-only item (review_tier {}, evidence_kinds {})",
            item["review_tier"].as_str().unwrap_or("unset"),
            item["evidence_kinds"]
        )));
    }
    if let Some(note) = ops[..entry.index]
        .iter()
        .filter(|op| op["op"] == "edit" && op["key"] == entry.key.as_str())
        .find_map(|op| op["fields"]["note"].as_str())
    {
        item["note"] = json!(note);
    }
    let evidence = py.module("plangraph.keeper.evidence_types")?;
    let status = |item: &Value| -> Result<Option<String>> {
        evidence
            .method(
                "live_evidence_status",
                &[&py.json(item)?, &py.json(&json!([]))?],
            )?
            .decode_json()
    };
    let Some(code) = status(&item)? else {
        return Ok(Ok(None));
    };
    if evidence
        .method("has_live_clause", &[&py.json(&item)?])?
        .truth()?
    {
        return Ok(Err(format!(
            "{code}: its Live: clause needs a deploy evidence row"
        )));
    }
    let cell = match protected_cell(py, store, entry)? {
        Ok(cell) => cell,
        Err(why) => return Ok(Err(why)),
    };
    let Some(reason) = reason(&cell) else {
        return Ok(Err(format!(
            "{code}: row {} on origin/main gives no 'no deploy needed: <reason>' line",
            entry.decision
        )));
    };
    let note = item["note"].as_str().unwrap_or_default();
    let line = format!("no deploy needed: {reason} ({})", entry.decision);
    let note = if note.is_empty() {
        line
    } else {
        format!("{note}\n{line}")
    };
    let cap: usize = py
        .module("plangraph.keeper.note_fold")?
        .attr("NOTE_CAP")?
        .decode_json()?;
    if note.chars().count() > cap {
        return Ok(Err(format!("{code}: the note has no room for the reason")));
    }
    Ok(Ok(Some(note)))
}

/// The decision cell of the unique row on the protected `origin/main`, when a router wrote it
/// and it closes this item by a bare token.
fn protected_cell(
    py: &Python,
    store: &Object<'_>,
    entry: &Held,
) -> Result<std::result::Result<String, String>> {
    let proof = py.module("plangraph.keeper.store_decision_close")?;
    let item = store.method("_item", &[&py.text(&entry.key)?])?;
    let read = proof.attr("_row")?;
    let now = store.method("now", &[])?;
    let Some(found) =
        read.call_preserving_error(&[store, &item, &now, &py.text(&entry.decision)?], || Ok(()))?
    else {
        return Ok(Err(py.take_error()));
    };
    let row: String = found.tuple_at(1)?.decode_json()?;
    let decisions = py.module("plangraph.keeper.evidence_decisions")?;
    let cell = decisions.method("_decision_cell", &[&py.text(&row)?])?;
    let scope: Value = decisions
        .method("close_commit_scope", &[&cell])?
        .decode_json()?;
    let router = row
        .split('|')
        .nth(4)
        .map(str::to_lowercase)
        .is_some_and(|by| {
            by.contains("router")
                || by.match_indices("routing-").any(|(at, prefix)| {
                    by[at + prefix.len()..].starts_with(|c: char| c.is_ascii_digit())
                })
        });
    if !router || scope.get(&entry.key) != Some(&Value::Null) {
        return Ok(Err(format!(
            "evidence_unverified: row {} on origin/main is no router row with a bare Closes token for it",
            entry.decision
        )));
    }
    Ok(Ok(cell.decode_json()?))
}

/// Answer for the ops the caller sent, and add why an item is still in review.
fn report<'py>(
    py: &'py Python,
    reply: &Object<'py>,
    added: &BTreeSet<usize>,
    sent: usize,
    warnings: Vec<String>,
) -> Result<Object<'py>> {
    let mut value: Value = reply.decode_json()?;
    if added.is_empty() && warnings.is_empty() {
        return Ok(reply.owned());
    }
    if let Some(results) = value["results"].as_array_mut() {
        let mut index = 0;
        results.retain(|_| {
            index += 1;
            !added.contains(&(index - 1))
        });
    }
    value["applied"] = json!(sent);
    if !warnings.is_empty() {
        // A top-level list replaces the per-op warnings in the caller's report, so keep those.
        let mut all: Vec<Value> = value["results"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|row| row["warnings"].as_array().into_iter().flatten().cloned())
            .collect();
        all.extend(warnings.into_iter().map(Value::from));
        value["warnings"] = json!(all);
    }
    py.json(&value)
}
