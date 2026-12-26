//! Plan closes from a narrow view while Keeper keeps the caller's Python values.
use super::super::{
    decision_reads::{field, is_a, says, text},
    Object, Python, Result,
};
use crate::keeper_policy::decision_sync::{with_close, Held};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Original operations and the fields the close planner reads at each position.
pub(super) struct Ops<'py> {
    originals: Vec<Object<'py>>,
    pub(super) view: Vec<Value>,
}

impl<'py> Ops<'py> {
    /// Capture the operations of a list. Keeper diagnoses missing or malformed lists.
    pub(super) fn read(py: &'py Python, body: &Object<'py>) -> Result<Option<Self>> {
        let ops = field(py, body, "ops")?;
        if !is_a(py, &ops, "list")? {
            return Ok(None);
        }
        let entries = py.module("builtins")?.method("tuple", &[&ops])?;
        let count = unsafe { (py.0.tuple_size)(entries.value) };
        let originals = (0..count)
            .map(|index| entries.tuple_at(index))
            .collect::<Result<Vec<_>>>()?;
        let view = originals
            .iter()
            .map(|op| view(py, op))
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(Self { originals, view }))
    }

    /// Splice in generated operations and copy only mappings whose note needs an edit.
    pub(super) fn splice(
        &self,
        py: &'py Python,
        body: &Object<'py>,
        adds: &[(&Held, String)],
    ) -> Result<(Object<'py>, BTreeSet<usize>)> {
        if adds.is_empty() {
            return Ok((body.owned(), BTreeSet::new()));
        }
        let (planned, added) = with_close(&self.view, adds);
        let ops = py.module("builtins")?.method("list", &[])?;
        let mut caller = self.originals.iter().zip(&self.view);
        for (index, op) in planned.iter().enumerate() {
            let op = if added.contains(&index) {
                py.json(op)?
            } else {
                let (original, before) = caller.next().ok_or("missing caller operation")?;
                let note = op["fields"]["note"]
                    .as_str()
                    .filter(|note| Some(*note) != before["fields"]["note"].as_str());
                match note {
                    Some(note) => with_note(py, original, note)?,
                    None => original.owned(),
                }
            };
            ops.method("append", &[&op])?;
        }
        let body = body.method("copy", &[])?;
        body.method("__setitem__", &[&py.text("ops")?, &ops])?;
        Ok((body, added))
    }
}

/// Extract only the fields used to identify a held close or find its earlier edit.
fn view(py: &Python, op: &Object<'_>) -> Result<Value> {
    let read = |name| text(py, &field(py, op, name)?);
    let op_view = match read("op")?.as_deref() {
        Some("legacy_state") if says(py, &field(py, op, "state")?, "in_review")? => {
            json!({"op": "legacy_state", "state": "in_review", "key": read("key")?, "note": read("note")?})
        }
        Some("edit") => {
            let fields = field(py, op, "fields")?;
            let fields = if is_a(py, &fields, "dict")? {
                json!({"note": text(py, &field(py, &fields, "note")?)?})
            } else {
                Value::Null
            };
            json!({"op": "edit", "key": read("key")?, "fields": fields})
        }
        Some("close_on_decision") => json!({"op": "close_on_decision", "key": read("key")?}),
        _ => Value::Null,
    };
    Ok(op_view)
}

/// Update the note using shallow copies, preserving all other values for Keeper.
fn with_note<'py>(py: &'py Python, original: &Object<'py>, note: &str) -> Result<Object<'py>> {
    let fields = field(py, original, "fields")?.method("copy", &[])?;
    fields.method("__setitem__", &[&py.text("note")?, &py.text(note)?])?;
    let op = original.method("copy", &[])?;
    op.method("__setitem__", &[&py.text("fields")?, &fields])?;
    Ok(op)
}
