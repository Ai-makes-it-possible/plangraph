//! Finish md-sync's held decision-only closes inside Keeper's own `apply_ops` batch. The added
//! ops are the ordinary verbs, so every check of the store still decides.
use super::{
    batch::{invoke, method},
    decision_reads::{field, says, text},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::decision_sync::{held, planned_notes, reason, unnumbered, Held};
use guard::{Bound, Checks, Document};
use request::Ops;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[path = "decision_guard.rs"]
mod guard;
#[path = "decision_sync_request.rs"]
mod request;
#[cfg(test)]
#[path = "decision_sync_tests.rs"]
pub(super) mod tests;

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
            guard::install(self)?;
            routes.set(INSTALLED, &self.module("builtins")?.attr("True")?)?;
        }
        Ok(())
    }
}

/// Plan additions for router md-sync batches and give other batches directly to Keeper.
unsafe extern "C" fn apply_ops(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        if !says(py, &principal.attr("role")?, "router")?
            || !says(py, &field(py, &body, "batch")?, "md-sync")?
        {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let Some(ops) = Ops::read(py, &body)? else {
            return original.forward_preserving_error(&args, || Ok(()));
        };
        let held = held(&ops.view);
        if held.is_empty() {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let batch = Batch {
            original: &original,
            store: args.tuple_at(0)?,
            principal,
            need: args.tuple_at(3)?,
            input: body,
            ops,
            held: &held,
        };
        let Some(adapter) = source(py, &batch)? else {
            return Ok(None);
        };
        let adapter = match adapter {
            None => return batch.finish(py, None),
            Some(Err(why)) => return batch.finish(py, Some(&Err(why))),
            Some(Ok(adapter)) => adapter,
        };
        // Every read of the log in this batch, Keeper's own close checks too, is this one read.
        let snapshot = adapter.method("snapshot", &[])?;
        guard::within(py, &snapshot, || {
            let Some(document) = guard::read(py, &adapter)? else {
                return Ok(None);
            };
            batch.finish(py, Some(&document))
        })
    })
}

/// One md-sync batch with held closes.
struct Batch<'a, 'py> {
    original: &'a Object<'py>,
    store: Object<'py>,
    principal: Object<'py>,
    need: Object<'py>,
    input: Object<'py>,
    ops: Ops<'py>,
    held: &'a [Held],
}

impl<'py> Batch<'_, 'py> {
    /// Add the closes that can be built to the batch and answer for the caller's own ops.
    fn finish(&self, py: &'py Python, document: Option<&Document>) -> Result<Option<Object<'py>>> {
        let Some((mut adds, mut bound, mut warnings)) =
            prepare(py, &self.store, &self.ops.view, self.held, document)?
        else {
            return Ok(None);
        };
        let call = |input: &Object<'py>| {
            let args = [&self.store, &self.principal, input, &self.need];
            self.original.call_preserving_error(&args, || Ok(()))
        };
        loop {
            let _checks = Checks::of(std::mem::take(&mut bound));
            // Try the closes first: a refused one must leave md-sync's own batch as it was.
            let (sent, added) = self.ops.splice(py, &self.input, &adds)?;
            let dry = if adds.is_empty() {
                true
            } else {
                let preview = sent.method("copy", &[])?;
                let yes = py.module("builtins")?.attr("True")?;
                preview.method("__setitem__", &[&py.text("dry_run")?, &yes])?;
                call(&preview)?.is_some()
            };
            let reply = if dry { call(&sent)? } else { None };
            if let Some(reply) = reply {
                let preview = field(py, &self.input, "dry_run")?.value
                    == py.module("builtins")?.attr("True")?.value;
                warnings.extend(
                    adds.iter()
                        .map(|(entry, note)| closed(entry, note, preview)),
                );
                return report(py, &reply, &added, self.ops.view.len(), warnings).map(Some);
            }
            if adds.is_empty() {
                return Ok(None);
            }
            let Some(error) = py.take_refusal()? else {
                return Ok(None);
            };
            let error = unnumbered(error.lines().next().unwrap_or_default());
            bound = Checks::take();
            match adds.iter().position(|(entry, _)| names(error, &entry.key)) {
                Some(index) => {
                    let key = &adds.remove(index).0.key;
                    bound.retain(|one| one.key != *key);
                    warnings.push(stays(key, error));
                }
                None => {
                    bound.clear();
                    for (entry, _) in adds.drain(..) {
                        warnings.push(stays(&entry.key, error));
                    }
                }
            }
        }
    }
}

/// The decisions adapter Keeper's own close reads through, or why it cannot serve this route. The
/// inner `None` means that no held item needs the log. The outer one leaves a Python error pending.
#[allow(clippy::type_complexity)]
fn source<'py>(
    py: &'py Python,
    batch: &Batch<'_, 'py>,
) -> Result<Option<Option<std::result::Result<Object<'py>, &'static str>>>> {
    for entry in batch.held {
        let Some(assessed) = assess(py, &batch.store, &batch.ops.view, entry)? else {
            return Ok(None);
        };
        let Assessed::NeedsRow { item, .. } = assessed else {
            continue;
        };
        let now = batch.store.method("now", &[])?;
        let context = batch.store.attr("_ctx")?;
        let Some(context) = context.call_preserving_error(&[&item, &now], || Ok(()))? else {
            return Ok(None);
        };
        let adapter = context.attr("decisions")?;
        let adapter = if !adapter.attr_or_none("_path")?.truth()? {
            Err("evidence_unverified: decisions repository is not configured")
        } else if !adapter.attr_or_none("_from_origin")?.truth()? {
            Err("evidence_unverified: decisions are not read from origin/main")
        } else {
            Ok(adapter)
        };
        return Ok(Some(Some(adapter)));
    }
    Ok(Some(None))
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

/// The line that md-sync logs for an item this pass closed, or would close in a preview.
fn closed(entry: &Held, note: &str, preview: bool) -> String {
    let reason = note.lines().last().unwrap_or_default();
    let verb = if preview { "would close" } else { "closed" };
    format!("{} {verb} on {}: {reason}", entry.key, entry.decision)
}

type Prepared<'a> = (Vec<(&'a Held, String)>, Vec<Bound>, Vec<String>);

/// What the store says about one held item, before the decision row is read.
enum Assessed<'py> {
    Nothing,
    Stays(String),
    NeedsRow {
        item: Object<'py>,
        code: String,
        base: String,
        expected: String,
    },
}

/// Build the closes from the log the batch was read with. That read released the request lock, so
/// every item is read after it. `None` leaves a Python error pending.
fn prepare<'a>(
    py: &Python,
    store: &Object<'_>,
    ops: &[Value],
    held: &'a [Held],
    document: Option<&Document>,
) -> Result<Option<Prepared<'a>>> {
    let (mut adds, mut bound, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for entry in held {
        let Some(assessed) = assess(py, store, ops, entry)? else {
            return Ok(None);
        };
        let (code, base, expected) = match assessed {
            Assessed::Nothing => continue,
            Assessed::Stays(why) => {
                warnings.push(stays(&entry.key, &why));
                continue;
            }
            Assessed::NeedsRow {
                code,
                base,
                expected,
                ..
            } => (code, base, expected),
        };
        let cell = match document {
            Some(Ok(text)) => guard::protected_row(py, text, entry)?,
            Some(Err(why)) => Err((*why).to_owned()),
            None => Err(format!("{code}: the item changed during this pass")),
        };
        let cell = match cell {
            Ok(cell) => cell,
            Err(why) => {
                warnings.push(stays(&entry.key, &why));
                continue;
            }
        };
        let Some(reason) = reason(&cell) else {
            warnings.push(stays(
                &entry.key,
                &format!(
                    "{code}: row {} on origin/main gives no 'no deploy needed: <reason>' line",
                    entry.decision
                ),
            ));
            continue;
        };
        let line = format!("no deploy needed: {reason} ({})", entry.decision);
        let note = if base.is_empty() {
            line
        } else {
            format!("{base}\n{line}")
        };
        let cap: usize = py
            .module("plangraph.keeper.note_fold")?
            .attr("NOTE_CAP")?
            .decode_json()?;
        if note.chars().count() > cap {
            let why = format!("{code}: the note has no room for the reason");
            warnings.push(stays(&entry.key, &why));
            continue;
        }
        bound.push(Bound {
            key: entry.key.clone(),
            note: note.clone(),
            expected,
        });
        adds.push((entry, note));
    }
    Ok(Some((adds, bound, warnings)))
}

/// Judge the stored item alone. `None` leaves the read's Python error pending.
fn assess<'py>(
    py: &'py Python,
    store: &Object<'py>,
    ops: &[Value],
    entry: &Held,
) -> Result<Option<Assessed<'py>>> {
    let key = py.text(&entry.key)?;
    let Some(row) = store
        .attr("_item")?
        .call_preserving_error(&[&key], || Ok(()))?
    else {
        return Ok(None);
    };
    if row.value == py.module("builtins")?.attr("None")?.value {
        return Ok(Some(Assessed::Nothing));
    }
    // Only what was declared before this batch counts: md-sync may rewrite kinds and tier itself.
    let kind = text(py, &field(py, &row, "kind")?)?.unwrap_or_else(|| "unset".into());
    let state = text(py, &field(py, &row, "state")?)?.unwrap_or_else(|| "unset".into());
    let tier = text(py, &field(py, &row, "review_tier")?)?.unwrap_or_else(|| "unset".into());
    let kinds: Value = field(py, &row, "evidence_kinds")?.decode_json()?;
    let declared = kind != "operator_task"
        && state == "open"
        && tier == "none"
        && kinds
            .as_array()
            .is_some_and(|kinds| kinds.iter().all(|k| k == "decision" || k == "any"));
    if !declared {
        return Ok(Some(Assessed::Stays(format!(
            "not a declared decision-only item (review_tier {tier}, evidence_kinds {kinds}, \
             state {state}, kind {kind}); it has to be open, no operator task, tier none with decision kinds"
        ))));
    }
    let stored = text(py, &field(py, &row, "note")?)?.unwrap_or_default();
    let (planned, before) = planned_notes(ops, entry);
    let base = planned.map_or_else(|| stored.clone(), str::to_owned);
    let expected = before.map_or(stored, str::to_owned);
    let item = row.method("copy", &[])?;
    item.method("__setitem__", &[&py.text("note")?, &py.text(&base)?])?;
    let evidence = py.module("plangraph.keeper.evidence_types")?;
    let status: Option<String> = evidence
        .method("live_evidence_status", &[&item, &py.json(&json!([]))?])?
        .decode_json()?;
    let Some(code) = status else {
        return Ok(Some(Assessed::Nothing));
    };
    if evidence.method("has_live_clause", &[&item])?.truth()? {
        return Ok(Some(Assessed::Stays(format!(
            "{code}: its Live: clause needs a deploy evidence row"
        ))));
    }
    Ok(Some(Assessed::NeedsRow {
        item,
        code,
        base,
        expected,
    }))
}

/// Answer for the ops the caller sent, and add why an item is still in review.
fn report<'py>(
    py: &'py Python,
    reply: &Object<'py>,
    added: &BTreeSet<usize>,
    sent: usize,
    warnings: Vec<String>,
) -> Result<Object<'py>> {
    if added.is_empty() && warnings.is_empty() {
        return Ok(reply.owned());
    }
    let mut value: Value = reply.decode_json()?;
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
