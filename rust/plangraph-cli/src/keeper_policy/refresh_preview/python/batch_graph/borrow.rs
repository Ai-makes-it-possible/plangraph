//! Loan read-only rows to Keeper methods that only inspect the graph.
use super::{active, wrap, Interpreter};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PyString, PyTuple},
};
use std::cell::RefCell;

#[derive(Clone, Default)]
pub(super) enum Rows {
    #[default]
    Detached,
    ReadOnly,
    Cancel,
    Edit(String),
}

thread_local! {
    static ROWS: RefCell<Rows> = const { RefCell::new(Rows::Detached) };
}

/// Scope the explicit read-only and single-row-edit callers.
pub(super) fn install(interpreter: &Interpreter, store: &Bound<'_, PyAny>) -> PyResult<()> {
    for name in [
        "_create",
        "_check_definition_dependency_caps",
        "_final_validation",
        "_oversight_gate",
    ] {
        wrap(interpreter, store, name, read_only)?;
    }
    wrap(interpreter, store, "_cancel", cancel)?;
    wrap(interpreter, store, "_cancel_repairs", read_only)?;
    wrap(interpreter, store, "_edit", edit)?;
    wrap(interpreter, store, "_recheck_change_under_lock", recheck)?;
    let py = store.py();
    let original = store.getattr("_changed")?.unbind();
    let changed = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        if ROWS.with(|rows| matches!(*rows.borrow(), Rows::Cancel)) {
            // This proposed graph only goes to _validate_change, which records the key.
            Ok(args.get_item(0)?.unbind())
        } else {
            original
                .bind(args.py())
                .call(args, kwargs)
                .map(Bound::unbind)
        }
    })?;
    let static_method = py
        .import("builtins")?
        .getattr("staticmethod")?
        .call1((changed,))?;
    store.setattr("_changed", static_method)
}

/// The ordinary private reader still hands out a fully detached list.
pub(super) fn mode() -> Rows {
    ROWS.with(|rows| rows.borrow().clone())
}

/// Read-only consumers get immutable mappings with immutable nested values.
pub(super) fn frozen(row: &Bound<'_, PyDict>) -> PyResult<Py<PyAny>> {
    let py = row.py();
    let view = row.copy()?;
    for field in ["depends_on", "evidence_kinds"] {
        let list = view
            .get_item(field)?
            .ok_or_else(|| pyo3::exceptions::PyKeyError::new_err(field))?
            .cast_into::<PyList>()?;
        let values = list
            .iter()
            .map(|value| freeze_value(&value))
            .collect::<PyResult<Vec<_>>>()?;
        view.set_item(field, PyTuple::new(py, values)?)?;
    }
    py.import("types")?
        .getattr("MappingProxyType")?
        .call1((view,))
        .map(Bound::unbind)
}

/// Legacy evidence lists can contain nested values, which are read but never modified here.
fn freeze_value(value: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = value.py();
    if let Ok(list) = value.cast::<PyList>() {
        let values = list
            .iter()
            .map(|entry| freeze_value(&entry))
            .collect::<PyResult<Vec<_>>>()?;
        return Ok(PyTuple::new(py, values)?.into_any().unbind());
    }
    if let Ok(dict) = value.cast::<PyDict>() {
        let view = PyDict::new(py);
        for (key, entry) in dict.iter() {
            view.set_item(key, freeze_value(&entry)?)?;
        }
        return py
            .import("types")?
            .getattr("MappingProxyType")?
            .call1((view,))
            .map(Bound::unbind);
    }
    Ok(value.clone().unbind())
}

/// Pass only immutable views to consumers with no graph-row writes.
fn read_only(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    scoped(original, args, kwargs, Rows::ReadOnly)
}

/// In a batch the cancellation candidates go only to the deferred validator.
fn cancel(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    if args.get_item(0)?.getattr("_batch")?.is_none() {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    scoped(original, args, kwargs, Rows::Cancel)
}

/// An edit mutates its own candidate row. All other candidates can be shared.
fn edit(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let mode = if let Ok(key) = args.get_item(2).and_then(|key| key.extract()) {
        Rows::Edit(key)
    } else {
        Rows::Detached
    };
    scoped(original, args, kwargs, mode)
}

/// Restore the borrow mode after every call, including a refused mutation.
fn scoped(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
    mode: Rows,
) -> PyResult<Py<PyAny>> {
    let store = args.get_item(0)?;
    if active(&store).is_none_or(|batch| !batch.in_transaction()) {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    let previous = ROWS.replace(mode);
    let result = original.call(args, kwargs);
    ROWS.replace(previous);
    result.map(Bound::unbind)
}

/// Keep the in-lock dependency cap check and record the touched key.
/// The hypothetical graph was only needed for immediate validation outside a batch.
fn recheck(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let store = args.get_item(0)?;
    let Some(batch) = active(&store).filter(|batch| batch.in_transaction()) else {
        return original.call(args, kwargs).map(Bound::unbind);
    };
    if args.len() != 4 || store.getattr("_batch")?.is_none() {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    let py = args.py();
    let key = args.get_item(1)?.cast_into::<PyString>()?;
    let deps = args.get_item(2)?;
    let derived = args.get_item(3)?.is_truthy()?;
    let (index, previous) = batch.dependency_index(&store, key.to_str()?, &deps, derived)?;
    store.call_method1("_check_dependency_cap", (&key, deps, index, previous))?;
    let names = PyDict::new(py);
    names.set_item("affected", PyTuple::new(py, [&key])?)?;
    store.call_method("_validate_change", (py.None(), py.None()), Some(&names))?;
    Ok(py.None())
}
