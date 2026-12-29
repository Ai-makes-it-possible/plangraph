//! Take the decision document from origin for this automatic close attempt.
use super::{
    super::{
        batch::{invoke, method},
        decision_reads::head,
        delivery::refused,
        MethodDef, Object, Python, Raw, Result,
    },
    DECISIONS,
};

pub(super) static SNAPSHOT: MethodDef = method(c"native_merge_write_decisions", snapshot);

/// Fetch once when the candidate first needs a decision, before its transaction.
unsafe extern "C" fn snapshot(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, args| {
        let (view, state, original) = (data.tuple_at(0)?, data.tuple_at(1)?, data.tuple_at(2)?);
        let key = py.text(DECISIONS)?;
        if !state.method("__contains__", &[&key])?.truth()? {
            if state.method("get", &[&py.text("writing")?])?.truth()? {
                return refused(
                    py,
                    "conflict",
                    "merge close decisions were not read before the write",
                );
            }
            let item = args.tuple_at(0)?;
            let item_key = item.method("__getitem__", &[&py.text("key")?])?;
            let fresh = for_write(py, &view, &item_key)?;
            view.set(DECISIONS, &fresh)?;
            state.method("__setitem__", &[&key, &fresh])?;
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Project the fetched document through the Store's existing landing snapshot parser.
fn for_write<'py>(py: &'py Python, view: &Object<'py>, key: &Object<'py>) -> Result<Object<'py>> {
    let none = py.module("builtins")?.attr("None")?;
    let adapter = view.method("_adapter", &[&py.text("decisions")?])?;
    if !adapter.attr_or_none("_path")?.truth()? {
        return Ok(none);
    }
    let Ok(Ok(document)) = head::read_origin(py, &adapter) else {
        return Ok(none);
    };
    py.with(&adapter.method("snapshot", &[])?, |_| {
        let local = adapter.attr("_local")?;
        let previous = local.attr("snapshot")?;
        let snapshot = py.dict()?;
        snapshot.method("__setitem__", &[&py.text("text")?, &document.text])?;
        local.set("snapshot", &snapshot)?;
        let result = view.method("_decision_snapshot", &[&py.arguments(&[key])?]);
        local.set("snapshot", &previous)?;
        result
    })
}
