//! Loan read-only rows to Keeper methods that only inspect the graph.
use super::{active, wrap, Interpreter};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PyString, PyTuple},
};
use std::{cell::RefCell, collections::BTreeSet};

#[derive(Clone, Default)]
pub(super) enum Rows {
    #[default]
    Detached,
    ReadOnly,
    Cancel,
    Edit(String, Option<EditInputs>),
    Create {
        gates: BTreeSet<String>,
        fixes: BTreeSet<String>,
    },
    Caps {
        gates: BTreeSet<String>,
        deps: BTreeSet<String>,
    },
}

#[derive(Clone, Default)]
pub(super) struct EditInputs {
    pub(super) deps: BTreeSet<String>,
    pub(super) fixes: Option<String>,
    pub(super) include_current_deps: bool,
}

thread_local! {
    static ROWS: RefCell<Rows> = const { RefCell::new(Rows::Detached) };
}

/// Scope the explicit read-only and single-row-edit callers.
pub(super) fn install(interpreter: &Interpreter, store: &Bound<'_, PyAny>) -> PyResult<()> {
    wrap(interpreter, store, "_final_validation", read_only)?;
    wrap(interpreter, store, "_cancel", cancel)?;
    wrap(interpreter, store, "_cancel_repairs", read_only)?;
    wrap(interpreter, store, "_create", create)?;
    wrap(interpreter, store, "_under_gate", under_gate)?;
    wrap(
        interpreter,
        store,
        "_check_definition_dependency_caps",
        caps,
    )?;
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
    let store = args.get_item(0)?;
    if active(&store).is_none_or(|batch| !batch.in_transaction()) || args.len() < 4 {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    let mode = if let Ok(key) = args.get_item(2).and_then(|key| key.extract::<String>()) {
        let fields = args.get_item(3)?;
        let mut inputs = edit_inputs(&fields)?;
        if let (Some(inputs), Some(crate::spec::prerequisite_git::Policy::Verified(policy))) = (
            &mut inputs,
            super::super::spec_prerequisites::observed_spec(&key),
        ) {
            inputs.include_current_deps = !policy.items.is_empty();
            inputs.deps.extend(policy.items);
        }
        if store
            .call_method1("resolve_key", (&key,))?
            .extract::<String>()?
            != key
        {
            Rows::Detached
        } else {
            Rows::Edit(key, inputs)
        }
    } else {
        Rows::Detached
    };
    scoped(original, args, kwargs, mode)
}

/// An unexpanded replacement form uses the general graph loan.
fn edit_inputs(fields: &Bound<'_, PyAny>) -> PyResult<Option<EditInputs>> {
    let Ok(fields) = fields.cast::<PyDict>() else {
        return Ok(None);
    };
    let mut inputs = EditInputs::default();
    if let Some(deps) = fields.get_item("depends_on")? {
        if !deps.is_instance_of::<PyList>() && !deps.is_instance_of::<PyTuple>() {
            return Ok(None);
        }
        for dep in deps.try_iter()? {
            if let Ok(dep) = dep?.extract() {
                inputs.deps.insert(dep);
            }
        }
    }
    inputs.fixes = fields
        .get_item("fixes")?
        .and_then(|value| value.extract().ok());
    Ok(Some(inputs))
}

/// Collect attachments and fix targets from the definitions the Store normalized.
fn create(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    scoped(
        original,
        args,
        kwargs,
        Rows::Create {
            gates: BTreeSet::new(),
            fixes: BTreeSet::new(),
        },
    )
}

/// Capture a successfully checked gate and the definition that names it.
fn under_gate(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let gate = original.call(args, kwargs)?;
    ROWS.with(|rows| -> PyResult<()> {
        if let Rows::Create { gates, fixes } = &mut *rows.borrow_mut() {
            if !gate.is_none() {
                gates.insert(gate.get_item("key")?.extract()?);
            }
            if let Ok(fix) = args.get_item(2)?.get_item("fixes")?.extract() {
                fixes.insert(fix);
            }
        }
        Ok(())
    })?;
    Ok(gate.unbind())
}

/// Loan the current targets, attachment gates, and split-gate suggestions.
fn caps(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let mut deps = BTreeSet::new();
    let mut gates = BTreeSet::new();
    if active(&args.get_item(0)?).is_some_and(|batch| batch.in_transaction()) {
        for definition in args.get_item(1)?.try_iter()? {
            let dependencies: Vec<String> = definition?.get_item("depends_on")?.extract()?;
            deps.extend(dependencies);
        }
        for attachment in args.get_item(2)?.try_iter()? {
            let gate: String = attachment?.get_item(1)?.get_item("key")?.extract()?;
            gates.extend([format!("{gate}-A"), format!("{gate}-B"), gate]);
        }
    }
    scoped(original, args, kwargs, Rows::Caps { gates, deps })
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
    store.call_method1("_check_dependency_cap", (&key, &deps, index, previous))?;
    let names = PyDict::new(py);
    names.set_item("affected", PyTuple::new(py, [&key])?)?;
    store.call_method("_validate_change", (py.None(), py.None()), Some(&names))?;
    batch.stage_edges(&store, key.to_str()?, &deps)?;
    Ok(py.None())
}
